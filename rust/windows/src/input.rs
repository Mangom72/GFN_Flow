//! Keyboard and mouse input through SendInput, the same queue a real device uses, so the GFN
//! stream sees it. Macros store Linux evdev codes (Set 1 scan codes for the main keyboard).

use std::thread::sleep;
use std::time::Duration;

use gfn_core::detection::Window;
use gfn_core::runner::Device;
use gfn_core::{Error, Result};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MapVirtualKeyExW, SendInput, ToUnicodeEx, VkKeyScanExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SetCursorPos,
};

use crate::window;

/// The GFN stream needs a moment after a focus change before it takes input.
pub const FOCUS_SETTLE_MS: u64 = 200;
/// Match the timing of ydotool's text and click actions on Linux.
pub const TEXT_HOLD_MS: u64 = 20;
pub const TEXT_GAP_MS: u64 = 20;
pub const CLICK_DELAY_MS: u64 = 25;

const VK_SHIFT: usize = 0x10;
const VK_CAPITAL: i32 = 0x14;

/// evdev codes of extended keys → their Set 1 scan code (sent with the extended flag).
fn extended(code: u16) -> Option<u16> {
    Some(match code {
        96 => 0x1c,  // KP Enter
        97 => 0x1d,  // Right Ctrl
        98 => 0x35,  // KP /
        99 => 0x37,  // SysRq
        100 => 0x38, // Right Alt
        102 => 0x47, // Home
        103 => 0x48, // Up
        104 => 0x49, // Page Up
        105 => 0x4b, // Left
        106 => 0x4d, // Right
        107 => 0x4f, // End
        108 => 0x50, // Down
        109 => 0x51, // Page Down
        110 => 0x52, // Insert
        111 => 0x53, // Delete
        125 => 0x5b, // Left Win
        126 => 0x5c, // Right Win
        127 => 0x5d, // Menu
        _ => return None,
    })
}

/// evdev codes sent as virtual keys: Pause, volume, F13–F24.
fn special_vk(code: u16) -> Option<u16> {
    Some(match code {
        119 => 0x13,
        113 => 0xad,
        114 => 0xae,
        115 => 0xaf,
        183..=194 => 0x7c + code - 183,
        _ => return None,
    })
}

/// The evdev code of a physical key from a low-level hook event, the inverse of playback.
pub fn evdev_code(vk: u32, scan: u32, flags: u32) -> Option<u16> {
    if let Some(code) = (0..=255u16).find(|c| special_vk(*c).map(u32::from) == Some(vk)) {
        return Some(code);
    }
    let code = if flags & 1 != 0 { (0..=255u16).find(|c| extended(*c).map(u32::from) == Some(scan))? } else { u16::try_from(scan).ok()? };
    (code != 0).then_some(code)
}

pub fn keyboard(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

pub fn mouse(flags: u32, data: i32, dx: i32, dy: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

pub fn key_packet(code: u16, down: bool) -> Result<INPUT> {
    let release = if down { 0 } else { KEYEVENTF_KEYUP };
    if let Some(scan) = extended(code) {
        return Ok(keyboard(0, scan, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | release));
    }
    if let Some(vk) = special_vk(code) {
        return Ok(keyboard(vk, 0, release));
    }
    if (1..=83).contains(&code) || matches!(code, 86 | 87 | 88) {
        return Ok(keyboard(0, code, KEYEVENTF_SCANCODE | release));
    }
    Err(Error::msg(format!("This key is unavailable on the Windows keyboard: {code}.")))
}

/// One key or mouse button of an input replacement.
pub fn input_packet(input: gfn_core::remap::Input, down: bool) -> Result<INPUT> {
    match input {
        gfn_core::remap::Input::Key(code) => key_packet(code, down),
        gfn_core::remap::Input::Button(button) => {
            let (press, release, data) = button_flags(button)?;
            Ok(mouse(if down { press } else { release }, data, 0, 0))
        }
    }
}

pub fn emit(packets: &[INPUT]) -> Result<()> {
    if packets.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(packets.len() as u32, packets.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize != packets.len() {
        return Err(Error::msg("Windows rejected macro input."));
    }
    Ok(())
}

pub fn cursor_position() -> Result<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return Err(Error::msg("Could not read the cursor position."));
    }
    Ok((point.x, point.y))
}

/// Move the pointer with real input, then pin it to the exact pixel. A SetCursorPos warp alone
/// is invisible to the GFN stream, which can then place the click at the old position.
pub fn pointer_to(x: i32, y: i32) -> Result<()> {
    let (left, top, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    };
    // Windows maps a normalized n to left + n * width / 65536; invert exactly.
    let nx = (((x - left) as i64 * 65536 + width as i64 - 1) / width as i64) as i32;
    let ny = (((y - top) as i64 * 65536 + height as i64 - 1) / height as i64) as i32;
    emit(&[mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_ABSOLUTE, 0, nx, ny)])?;
    if cursor_position()? != (x, y) && unsafe { SetCursorPos(x, y) } == 0 {
        return Err(Error::msg("Windows rejected the cursor movement."));
    }
    Ok(())
}

/// Relative motion like a real mouse; resets the idle timer, unlike SetCursorPos.
pub fn nudge_mouse(dx: i32, dy: i32) -> Result<()> {
    emit(&[mouse(MOUSEEVENTF_MOVE, 0, dx, dy)])
}

fn button_flags(button: u8) -> Result<(u32, u32, i32)> {
    Ok(match button {
        0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        3 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
        4 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
        _ => return Err(Error::msg("This mouse button is unavailable on Windows.")),
    })
}

fn tap(press: &[INPUT], release: &[INPUT], hold_ms: u64) -> Result<()> {
    let pressed = emit(press);
    sleep(Duration::from_millis(hold_ms));
    let released = emit(release);
    pressed.and(released)
}

fn caps_locked() -> bool {
    unsafe {
        // GetKeyState is queue based: give this thread a queue and let Windows sync first.
        let mut message: MSG = std::mem::zeroed();
        PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        GetKeyState(VK_CAPITAL) & 1 != 0
    }
}

/// The physical key (scan code, with Shift?) that types `ch` in `layout`; None for others.
fn text_key(ch: u16, layout: isize, caps_lock: bool) -> Option<(u16, bool)> {
    let mapping = unsafe { VkKeyScanExW(ch, layout as _) };
    if !(0..=0x1ff).contains(&mapping) {
        return None; // Only unmodified and Shift mappings are sent as keys.
    }
    let vk = (mapping & 0xff) as u32;
    let scan = unsafe { MapVirtualKeyExW(vk, MAPVK_VK_TO_VSC, layout as _) } as u16;
    if scan == 0 {
        return None;
    }
    let shift = mapping & 0x100 != 0;
    if !caps_lock {
        return Some((scan, shift));
    }
    // Keep physical keys for streamed games: find which Shift state gives `ch` with Caps Lock.
    let mut state = [0u8; 256];
    state[VK_CAPITAL as usize] = 1;
    let mut output = [0u16; 8];
    for candidate in [shift, !shift] {
        state[VK_SHIFT] = if candidate { 0x80 } else { 0 };
        let length = unsafe { ToUnicodeEx(vk, scan as u32, state.as_ptr(), output.as_mut_ptr(), output.len() as i32, 4, layout as _) };
        if length == 1 && output[0] == ch {
            return Some((scan, candidate));
        }
    }
    None
}

pub fn type_text(text: &str, delay_ms: i64) -> Result<()> {
    let target = window::foreground();
    let thread = unsafe { GetWindowThreadProcessId(target, std::ptr::null_mut()) };
    let layout = unsafe { GetKeyboardLayout(thread) } as isize;
    let caps_lock = caps_locked();
    let gap = if delay_ms > 0 { delay_ms as u64 } else { TEXT_GAP_MS };
    for ch in text.chars() {
        if window::foreground() != target {
            return Err(Error::msg("Game focus changed during text input."));
        }
        let mut units = [0u16; 2];
        let encoded = ch.encode_utf16(&mut units);
        match (encoded.len() == 1).then(|| text_key(encoded[0], layout, caps_lock)).flatten() {
            Some((scan, shift)) => {
                let mut press = vec![keyboard(0, scan, KEYEVENTF_SCANCODE)];
                let mut release = vec![keyboard(0, scan, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)];
                if shift {
                    press.insert(0, key_packet(42, true)?);
                    release.push(key_packet(42, false)?);
                }
                tap(&press, &release, TEXT_HOLD_MS)?;
            }
            None => {
                for unit in encoded.iter() {
                    tap(
                        &[keyboard(0, *unit, KEYEVENTF_UNICODE)],
                        &[keyboard(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)],
                        TEXT_HOLD_MS,
                    )?;
                }
            }
        }
        sleep(Duration::from_millis(gap));
    }
    Ok(())
}

/// Held modifiers as a shortcut mask: Alt=1, Ctrl=2, Shift=4, Win=8.
pub fn keyboard_modifiers() -> u32 {
    let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
    let mut mask = 0;
    if down(0x12) {
        mask |= 1;
    }
    if down(0x11) {
        mask |= 2;
    }
    if down(0x10) {
        mask |= 4;
    }
    if down(0x5b) || down(0x5c) {
        mask |= 8;
    }
    mask
}

/// Playback through SendInput.
pub struct WinDevice;

impl Device for WinDevice {
    fn active_window(&self) -> Result<Window> {
        Ok(window::active_window())
    }

    fn keys(&self, events: &[(u16, bool)], delay_ms: u64) -> Result<()> {
        let packets: Vec<INPUT> = events.iter().map(|(code, down)| key_packet(*code, *down)).collect::<Result<_>>()?;
        if delay_ms == 0 {
            return emit(&packets);
        }
        for packet in packets {
            emit(&[packet])?;
            sleep(Duration::from_millis(delay_ms));
        }
        Ok(())
    }

    fn button(&self, button: u8, pressed: bool) -> Result<()> {
        let (down, up, data) = button_flags(button)?;
        emit(&[mouse(if pressed { down } else { up }, data, 0, 0)])
    }

    fn wheel(&self, dx: i32, dy: i32) -> Result<()> {
        if dx != 0 {
            emit(&[mouse(MOUSEEVENTF_HWHEEL, dx * 120, 0, 0)])?;
        }
        if dy != 0 {
            emit(&[mouse(MOUSEEVENTF_WHEEL, dy * 120, 0, 0)])?;
        }
        Ok(())
    }

    fn pointer_to(&self, x: i32, y: i32) -> Result<()> {
        pointer_to(x, y)
    }

    fn type_text(&self, text: &str, delay_ms: i64) -> Result<()> {
        type_text(text, delay_ms)
    }

    fn focus_settle_ms(&self) -> u64 {
        FOCUS_SETTLE_MS
    }

    fn click_delay_ms(&self) -> u64 {
        CLICK_DELAY_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evdev_codes_map_to_scan_codes() {
        let packet = key_packet(30, true).unwrap(); // A
        let ki = unsafe { packet.Anonymous.ki };
        assert_eq!((ki.wVk, ki.wScan, ki.dwFlags), (0, 30, KEYEVENTF_SCANCODE));
        let up = unsafe { key_packet(103, false).unwrap().Anonymous.ki }; // Up arrow
        assert_eq!(up.wScan, 0x48);
        assert_eq!(up.dwFlags, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
        let f13 = unsafe { key_packet(183, true).unwrap().Anonymous.ki };
        assert_eq!(f13.wVk, 0x7c);
        assert!(key_packet(240, true).is_err());
    }
}
