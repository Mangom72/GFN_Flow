//! Physical keyboard and mouse events for the bounded recorder, from low-level hooks on the
//! recording thread. Injected input (our own playback) is ignored, and so are the app's own
//! shortcut chords, so pressing F9 to stop never lands in the macro.

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use gfn_core::recorder::{RawEvent, Source};
use gfn_core::settings::Chord;
use gfn_core::{Error, Result};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, MsgWaitForMultipleObjects,
    PM_REMOVE, PeekMessageW, QS_ALLINPUT, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL,
};

use crate::input::{cursor_position, evdev_code, keyboard_modifiers};

const KEYBOARD: u8 = 0;
const MOUSE: u8 = 1;

struct State {
    events: Vec<RawEvent>,
    ignored_chords: HashSet<Chord>,
    shortcut_keys: HashSet<u32>,
    ignored_held: HashSet<u32>,
    recorded_held: HashSet<u32>,
    point: (i32, i32),
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

impl State {
    fn add(&mut self, kind: u8, code: u16, value: i32, device: u8) {
        self.events.push(RawEvent { stamp: Instant::now(), device, kind, code, value });
    }

    fn record_shortcut_key(&mut self, vk: u32, down: bool) -> bool {
        if self.ignored_held.contains(&vk) {
            if !down {
                self.ignored_held.remove(&vk);
            }
            return false;
        }
        if !down {
            self.recorded_held.remove(&vk);
        } else if !self.recorded_held.contains(&vk) {
            if self.ignored_chords.contains(&(keyboard_modifiers(), vk)) {
                self.ignored_held.insert(vk);
                return false;
            }
            self.recorded_held.insert(vk);
        }
        true
    }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if event.flags & 0x12 == 0 {
            let down = event.flags & 0x80 == 0;
            STATE.with(|state| {
                let Ok(mut state) = state.try_borrow_mut() else { return };
                let Some(state) = state.as_mut() else { return };
                if (!state.shortcut_keys.contains(&event.vkCode) || state.record_shortcut_key(event.vkCode, down))
                    && let Some(key) = evdev_code(event.vkCode, event.scanCode, event.flags)
                {
                    state.add(1, key, i32::from(down), KEYBOARD);
                }
            });
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// A Windows wheel delta in notches, never zero: round(ticks / 120) or ±1.
fn notches(ticks: i16) -> i32 {
    let rounded = gfn_core::detection::round_half_even(f64::from(ticks) / 120.0);
    if rounded != 0 { rounded } else if ticks > 0 { 1 } else { -1 }
}

unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let event = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        if event.flags & 3 == 0 {
            STATE.with(|state| {
                let Ok(mut state) = state.try_borrow_mut() else { return };
                let Some(state) = state.as_mut() else { return };
                let (x, y) = (event.pt.x, event.pt.y);
                let (px, py) = state.point;
                if x != px {
                    state.add(2, 0, x - px, MOUSE);
                }
                if y != py {
                    state.add(2, 1, y - py, MOUSE);
                }
                state.point = (x, y);
                let high = (event.mouseData >> 16) as u16;
                match wparam as u32 {
                    0x201 => state.add(1, 272, 1, MOUSE),
                    0x202 => state.add(1, 272, 0, MOUSE),
                    0x204 => state.add(1, 273, 1, MOUSE),
                    0x205 => state.add(1, 273, 0, MOUSE),
                    0x207 => state.add(1, 274, 1, MOUSE),
                    0x208 => state.add(1, 274, 0, MOUSE),
                    message @ (0x20b | 0x20c) if high == 1 || high == 2 => {
                        let (vk, down) = (4 + u32::from(high), message == 0x20b);
                        if !state.shortcut_keys.contains(&vk) || state.record_shortcut_key(vk, down) {
                            state.add(1, 274 + high, i32::from(down), MOUSE);
                        }
                    }
                    message @ (0x20a | 0x20e) => {
                        let ticks = high as i16;
                        if ticks != 0 {
                            state.add(2, if message == 0x20a { 8 } else { 6 }, notches(ticks), MOUSE);
                        }
                    }
                    _ => {}
                }
            });
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Hooks on the current thread; `read` pumps its messages. Drop removes them.
pub struct InputDevices {
    hooks: Vec<HHOOK>,
}

impl InputDevices {
    pub fn open(keyboard: bool, mouse: bool, ignored_chords: HashSet<Chord>) -> Result<Self> {
        let shortcut_keys = ignored_chords.iter().map(|(_, key)| *key).collect();
        STATE.with(|state| {
            *state.borrow_mut() = Some(State {
                events: Vec::new(),
                ignored_chords,
                shortcut_keys,
                ignored_held: HashSet::new(),
                recorded_held: HashSet::new(),
                point: cursor_position().unwrap_or_default(),
            })
        });
        let mut devices = InputDevices { hooks: Vec::new() };
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let hooks: [(bool, i32, unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT); 2] =
            [(keyboard, WH_KEYBOARD_LL, on_key), (mouse, WH_MOUSE_LL, on_mouse)];
        for (enabled, kind, handler) in hooks {
            if enabled {
                let hook = unsafe { SetWindowsHookExW(kind, Some(handler), module, 0) };
                if hook.is_null() {
                    return Err(Error::msg("Windows could not start input recording."));
                }
                devices.hooks.push(hook);
            }
        }
        Ok(devices)
    }
}

impl Source for InputDevices {
    fn read(&mut self, timeout: Duration) -> Result<Vec<RawEvent>> {
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, timeout.as_millis() as u32, QS_ALLINPUT);
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Ok(STATE.with(|state| state.borrow_mut().as_mut().map(|s| std::mem::take(&mut s.events)).unwrap_or_default()))
    }
}

impl Drop for InputDevices {
    fn drop(&mut self) {
        for hook in self.hooks.drain(..) {
            unsafe { UnhookWindowsHookEx(hook) };
        }
        STATE.with(|state| *state.borrow_mut() = None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_notches() {
        assert_eq!(notches(120), 1);
        assert_eq!(notches(-120), -1);
        assert_eq!(notches(30), 1);
        assert_eq!(notches(-30), -1);
        assert_eq!(notches(360), 3);
    }

    #[test]
    fn key_codes_round_trip() {
        assert_eq!(evdev_code(0x41, 0x1e, 0), Some(30)); // A
        assert_eq!(evdev_code(0x26, 0x48, 1), Some(103)); // Up arrow
        assert_eq!(evdev_code(0xa3, 0x1d, 1), Some(97)); // Right Ctrl
        assert_eq!(evdev_code(0x13, 0x45, 0), Some(119)); // Pause
        assert_eq!(evdev_code(0x7c, 0x64, 0), Some(183)); // F13
    }
}
