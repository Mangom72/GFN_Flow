//! App shortcuts. Open/stop, VPN and anti-AFK are global (RegisterHotKey). The hotspot key and
//! per-macro keys are watched by a low-level keyboard hook, only while a GFN game is in front,
//! so they may use F12 and they never take a key away from other apps.
//!
//! RegisterHotKey knows no mouse buttons, so a side button used as any of these shortcuts comes
//! from a low-level mouse hook. That hook sees every mouse move, so it is installed only while a
//! side button is in use or a shortcut field waits for one.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use gfn_core::settings::{Chord, SHORTCUT_ACTIONS, is_mouse_chord, shortcut_chord, valid};
use gfn_core::detection::{Window, gfn_app_class};
use gfn_core::{Error, Result, pattern};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_HOTKEY,
    WM_QUIT, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::input::keyboard_modifiers;
use crate::window::active_window;

/// Ctrl+Alt+Space captures a calibration point.
pub const CALIBRATION_CHORD: Chord = (3, 0x20);
const WM_REBIND: u32 = WM_APP + 1;
/// Install or remove the mouse hook to match what is needed now.
const WM_MOUSE_HOOK: u32 = WM_APP + 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// "picker", "vpn", "afk", "hotspot" or "calibrate".
    Action(String),
    /// A shortcut pressed while a shortcut field is waiting for a key.
    Captured(Chord),
    /// A macro key in the focused GFN game: matching macro ids and the window address.
    Macro { ids: Vec<String>, address: String },
}

/// State the app updates and the hook reads.
#[derive(Default)]
pub struct Shared {
    /// A shortcut field is waiting for a key: shortcuts arrive as Captured.
    pub capturing: AtomicBool,
    /// Playback, recording or arming: macro keys pass through to the game.
    pub macro_blocked: AtomicBool,
    /// chord → [(title pattern, macro id)].
    pub macro_chords: RwLock<HashMap<Chord, Vec<(String, String)>>>,
    hotspot: Mutex<Option<Chord>>,
    /// Side buttons of the global shortcuts: chord → action.
    mouse_actions: RwLock<BTreeMap<Chord, String>>,
    /// Side buttons whose press was taken, as bits of their virtual keys.
    mouse_taken: AtomicUsize,
}

impl Shared {
    fn needs_mouse(&self) -> bool {
        self.capturing.load(Ordering::SeqCst)
            || self.mouse_taken.load(Ordering::SeqCst) != 0
            || !self.mouse_actions.read().unwrap().is_empty()
            || self.hotspot.lock().unwrap().is_some_and(is_mouse_chord)
            || self.macro_chords.read().unwrap().keys().any(|c| is_mouse_chord(*c))
    }

    /// What a press of a side button does; None leaves it to the app under the pointer.
    fn side_button(&self, chord: Chord, window: impl FnOnce() -> Window) -> Option<HotkeyEvent> {
        if self.capturing.load(Ordering::Relaxed) {
            return Some(HotkeyEvent::Captured(chord));
        }
        if let Some(action) = self.mouse_actions.read().ok()?.get(&chord) {
            return Some(HotkeyEvent::Action(action.clone()));
        }
        let hotspot = *self.hotspot.lock().ok()? == Some(chord);
        if !hotspot && !self.macro_chords.read().ok()?.contains_key(&chord) {
            return None;
        }
        let window = window();
        if hotspot {
            return gfn_app_class(&window.window_class).then(|| HotkeyEvent::Action("hotspot".into()));
        }
        self.macro_for(chord, &window)
    }

    /// The macros `chord` runs in `window`.
    fn macro_for(&self, chord: Chord, window: &Window) -> Option<HotkeyEvent> {
        if self.macro_blocked.load(Ordering::Relaxed) || !window.is_gfn_session() {
            return None;
        }
        let chords = self.macro_chords.read().ok()?;
        let ids: Vec<String> =
            chords.get(&chord)?.iter().filter(|(p, _)| pattern::search(p, &window.title)).map(|(_, id)| id.clone()).collect();
        (!ids.is_empty()).then(|| HotkeyEvent::Macro { ids, address: window.address.clone() })
    }
}

type Sink = Box<dyn Fn(HotkeyEvent) + Send + Sync>;

struct HookState {
    shared: Arc<Shared>,
    sink: Sink,
    held: AtomicBool,
    previous_key: AtomicU32,
    swallowed: AtomicU32,
}

static HOOK: OnceLock<HookState> = OnceLock::new();

fn macro_target(state: &HookState, vk: u32) -> Option<HotkeyEvent> {
    let chord = (keyboard_modifiers(), vk);
    if !state.shared.macro_chords.read().ok()?.contains_key(&chord) || state.shared.capturing.load(Ordering::Relaxed) {
        return None;
    }
    state.shared.macro_for(chord, &active_window())
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        if let Some(state) = HOOK.get() {
            let event = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if event.flags & 0x12 == 0 {
                let down = event.flags & 0x80 == 0;
                let vk = event.vkCode;
                if state.swallowed.load(Ordering::Relaxed) == vk && vk != 0 {
                    // The game never saw this key go down, so it must not see it repeat or go up.
                    if !down {
                        state.swallowed.store(0, Ordering::Relaxed);
                    }
                    return 1;
                }
                if down {
                    if let Some(event) = macro_target(state, vk) {
                        state.swallowed.store(vk, Ordering::Relaxed);
                        (state.sink)(event);
                        return 1;
                    }
                }
                let hotspot = *state.shared.hotspot.lock().unwrap();
                if let Some((modifiers, key)) = hotspot {
                    if state.previous_key.swap(key, Ordering::Relaxed) != key {
                        state.held.store(false, Ordering::Relaxed);
                    }
                    if vk == key {
                        let held = state.held.swap(down, Ordering::Relaxed);
                        if down && !held && !state.shared.capturing.load(Ordering::Relaxed) && keyboard_modifiers() == modifiers {
                            (state.sink)(HotkeyEvent::Action("hotspot".into()));
                        }
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Debug builds: GFN_FLOW_TEST_INPUT lets the side buttons of a test drive (SendInput) count.
fn ignored_flags() -> u32 {
    static FLAGS: OnceLock<u32> = OnceLock::new();
    *FLAGS.get_or_init(|| if cfg!(debug_assertions) && std::env::var_os("GFN_FLOW_TEST_INPUT").is_some() { 0 } else { 3 })
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let message = wparam as u32;
    if code >= 0 && (message == WM_XBUTTONDOWN || message == WM_XBUTTONUP) {
        if let Some(state) = HOOK.get() {
            let event = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
            let button = event.mouseData >> 16;
            if event.flags & ignored_flags() == 0 && (button == 1 || button == 2) {
                let key = 4 + button;
                let bit = 1usize << key;
                if message == WM_XBUTTONUP {
                    // The app under the pointer never saw the press, so it must not see the release.
                    if state.shared.mouse_taken.fetch_and(!bit, Ordering::SeqCst) & bit != 0 {
                        unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_MOUSE_HOOK, 0, 0) };
                        return 1;
                    }
                } else if let Some(event) = state.shared.side_button((keyboard_modifiers(), key), active_window) {
                    state.shared.mouse_taken.fetch_or(bit, Ordering::SeqCst);
                    (state.sink)(event);
                    return 1;
                }
            }
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// The low-level mouse hook of the listener thread, present only while it is needed.
struct MouseHook(HHOOK);

impl MouseHook {
    /// Returns whether the hook is as wanted.
    fn set(&mut self, wanted: bool) -> bool {
        if wanted && self.0.is_null() {
            self.0 = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), GetModuleHandleW(std::ptr::null()), 0) };
        } else if !wanted && !self.0.is_null() {
            unsafe { UnhookWindowsHookEx(self.0) };
            self.0 = std::ptr::null_mut();
        }
        wanted != self.0.is_null()
    }
}

struct Registry {
    mouse: MouseHook,
    registered: BTreeMap<Chord, i32>,
    bound: HashMap<i32, (Chord, String)>,
    next_id: i32,
}

impl Registry {
    fn register(&mut self, chord: Chord, taken: &[i32]) -> Option<i32> {
        let mut number = self.next_id;
        while self.bound.contains_key(&number) || taken.contains(&number) {
            number = number % 0xbfff + 1;
        }
        self.next_id = number % 0xbfff + 1;
        let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), number, MOD_NOREPEAT | chord.0, chord.1) } != 0;
        ok.then_some(number)
    }

    fn unregister(&self, number: i32) {
        unsafe { UnregisterHotKey(std::ptr::null_mut(), number) };
    }

    /// Register `shortcuts`; with `partial`, keep whatever registers instead of failing.
    fn apply(&mut self, shared: &Shared, shortcuts: &BTreeMap<String, String>, partial: bool, hook_ok: bool) -> Result<()> {
        let as_value = serde_json::to_value(shortcuts).unwrap_or_default();
        if !valid("shortcuts", &as_value) {
            return Err(Error::msg("Choose a different shortcut for each action."));
        }
        let get = |action: &str| shortcuts.get(action).filter(|l| !l.is_empty()).and_then(|l| shortcut_chord(l));
        let hotspot = get("hotspot");
        let mut desired: BTreeMap<Chord, String> = BTreeMap::new();
        let mut mouse: BTreeMap<Chord, String> = BTreeMap::new();
        for action in ["picker", "vpn", "afk"] {
            if let Some(chord) = get(action) {
                let shortcuts = if is_mouse_chord(chord) { &mut mouse } else { &mut desired };
                shortcuts.insert(chord, action.to_string());
            }
        }
        if (!mouse.is_empty() || hotspot.is_some_and(is_mouse_chord)) && !self.mouse.set(true) && !partial {
            return Err(Error::msg("The mouse button listener is unavailable."));
        }
        desired.insert(CALIBRATION_CHORD, "calibrate".into());
        let mut added: BTreeMap<Chord, i32> = BTreeMap::new();
        let result = (|| -> Result<()> {
            let current_hotspot = *shared.hotspot.lock().unwrap();
            if !partial && hotspot.is_some_and(|c| !is_mouse_chord(c)) && hotspot != current_hotspot {
                if !hook_ok {
                    return Err(Error::msg("The hotspot shortcut listener is unavailable."));
                }
                // The hook holds no global registration; probe for conflicts except F12, which
                // Windows reserves for the debugger.
                let chord = hotspot.unwrap();
                if chord.1 != 0x7b && !self.registered.contains_key(&chord) {
                    let taken: Vec<i32> = added.values().copied().collect();
                    match self.register(chord, &taken) {
                        Some(number) => self.unregister(number),
                        None => return Err(Error::msg("That shortcut is already in use or reserved by Windows.")),
                    }
                }
            }
            for chord in desired.keys() {
                if self.registered.contains_key(chord) {
                    continue;
                }
                let taken: Vec<i32> = added.values().copied().collect();
                match self.register(*chord, &taken) {
                    Some(number) => {
                        added.insert(*chord, number);
                    }
                    None if !partial => return Err(Error::msg("That shortcut is already in use or reserved by Windows.")),
                    None => {}
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            for number in added.values() {
                self.unregister(*number);
            }
            return Err(error);
        }
        for (chord, number) in &self.registered {
            if !desired.contains_key(chord) {
                self.unregister(*number);
            }
        }
        let mut available = self.registered.clone();
        available.extend(added);
        self.registered = desired.keys().filter_map(|c| available.get(c).map(|n| (*c, *n))).collect();
        self.bound = self.registered.iter().map(|(c, n)| (*n, (*c, desired[c].clone()))).collect();
        *shared.hotspot.lock().unwrap() = hotspot;
        *shared.mouse_actions.write().unwrap() = mouse;
        Ok(())
    }
}

type Request = (BTreeMap<String, String>, Sender<Result<()>>);

pub struct Hotkeys {
    thread_id: u32,
    requests: Sender<Request>,
    pub shared: Arc<Shared>,
    /// The shortcuts in effect.
    pub shortcuts: Mutex<BTreeMap<String, String>>,
    /// The saved shortcuts could not all be registered at startup; defaults are in use.
    pub startup_warning: bool,
    pub hook_installed: bool,
    pub registered_count: usize,
}

impl Hotkeys {
    /// Start listening. `sink` runs on the listener thread and must return quickly.
    pub fn start(shortcuts: BTreeMap<String, String>, sink: impl Fn(HotkeyEvent) + Send + Sync + 'static) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        if HOOK.set(HookState {
            shared: shared.clone(),
            sink: Box::new(sink),
            held: AtomicBool::new(false),
            previous_key: AtomicU32::new(0),
            swallowed: AtomicU32::new(0),
        }).is_err() {
            return Err(Error::msg("The shortcut listener is already running."));
        }
        let (request_tx, request_rx) = channel::<Request>();
        let (ready_tx, ready_rx) = channel();
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name("gfn-hotkeys".into())
            .spawn(move || unsafe {
                let mut message: MSG = std::mem::zeroed();
                // Create the message queue before reporting readiness.
                PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                let hook_handle: HHOOK = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0);
                let hook_ok = !hook_handle.is_null();
                let mut registry = Registry { mouse: MouseHook(std::ptr::null_mut()), registered: BTreeMap::new(), bound: HashMap::new(), next_id: 1 };
                let mut warning = false;
                let mut effective = shortcuts.clone();
                if registry.apply(&thread_shared, &shortcuts, false, hook_ok).is_err() {
                    warning = true;
                    effective = SHORTCUT_ACTIONS.iter().map(|(a, l)| (a.to_string(), l.to_string())).collect();
                    let _ = registry.apply(&thread_shared, &effective, true, hook_ok);
                }
                registry.mouse.set(thread_shared.needs_mouse());
                let _ = ready_tx.send((GetCurrentThreadId(), hook_ok, warning, effective, registry.bound.len()));
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    if message.message == WM_HOTKEY {
                        if let Some((chord, action)) = registry.bound.get(&(message.wParam as i32)) {
                            if let Some(state) = HOOK.get() {
                                let capturing = thread_shared.capturing.load(Ordering::Relaxed);
                                (state.sink)(if capturing { HotkeyEvent::Captured(*chord) } else { HotkeyEvent::Action(action.clone()) });
                            }
                        }
                    } else if message.message == WM_REBIND {
                        while let Ok((wanted, reply)) = request_rx.try_recv() {
                            let _ = reply.send(registry.apply(&thread_shared, &wanted, false, hook_ok));
                        }
                        registry.mouse.set(thread_shared.needs_mouse());
                    } else if message.message == WM_MOUSE_HOOK {
                        registry.mouse.set(thread_shared.needs_mouse());
                    }
                }
                registry.mouse.set(false);
                if hook_ok {
                    UnhookWindowsHookEx(hook_handle);
                }
                for number in registry.bound.keys() {
                    registry.unregister(*number);
                }
            })
            .map_err(|e| Error::msg(e.to_string()))?;
        let (thread_id, hook_installed, startup_warning, effective, registered_count) = ready_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| Error::msg("Windows hotkeys did not initialize."))?;
        Ok(Hotkeys {
            thread_id,
            requests: request_tx,
            shared,
            shortcuts: Mutex::new(effective),
            startup_warning,
            hook_installed,
            registered_count,
        })
    }

    /// Re-register with new shortcuts; on error nothing changes.
    pub fn change(&self, shortcuts: &BTreeMap<String, String>) -> Result<()> {
        let (reply_tx, reply_rx) = channel();
        self.requests.send((shortcuts.clone(), reply_tx)).map_err(|_| Error::msg("The shortcut listener is unavailable."))?;
        if unsafe { PostThreadMessageW(self.thread_id, WM_REBIND, 0, 0) } == 0 {
            return Err(Error::msg("The shortcut listener is unavailable."));
        }
        let result = reply_rx.recv_timeout(Duration::from_secs(2)).map_err(|_| Error::msg("The shortcut listener is unavailable."))?;
        if result.is_ok() {
            *self.shortcuts.lock().unwrap() = shortcuts.clone();
        }
        result
    }

    pub fn shortcut(&self, action: &str) -> String {
        self.shortcuts.lock().unwrap().get(action).cloned().unwrap_or_default()
    }

    pub fn set_macro_chords(&self, chords: HashMap<Chord, Vec<(String, String)>>) {
        *self.shared.macro_chords.write().unwrap() = chords;
        self.update_mouse_hook();
    }

    /// While `on`, shortcuts arrive as Captured, side buttons included.
    pub fn set_capturing(&self, on: bool) {
        self.shared.capturing.store(on, Ordering::SeqCst);
        self.update_mouse_hook();
    }

    fn update_mouse_hook(&self) {
        unsafe { PostThreadMessageW(self.thread_id, WM_MOUSE_HOOK, 0, 0) };
    }

    pub fn close(&self) {
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(title: &str) -> Window {
        Window { title: title.into(), window_class: "geforcenow".into(), address: "0x1".into(), ..Window::default() }
    }

    #[test]
    fn side_buttons_find_their_action() {
        let shared = Shared::default();
        let nowhere = || Window::default();
        assert!(!shared.needs_mouse());
        assert_eq!(shared.side_button((0, 5), nowhere), None);

        shared.mouse_actions.write().unwrap().insert((0, 5), "picker".into());
        assert!(shared.needs_mouse());
        assert_eq!(shared.side_button((0, 5), nowhere), Some(HotkeyEvent::Action("picker".into())));
        assert_eq!(shared.side_button((2, 5), nowhere), None);
        assert_eq!(shared.side_button((0, 6), nowhere), None);

        shared.capturing.store(true, Ordering::SeqCst);
        assert_eq!(shared.side_button((2, 6), nowhere), Some(HotkeyEvent::Captured((2, 6))));
    }

    #[test]
    fn side_button_macros_run_only_in_their_game() {
        let shared = Shared::default();
        shared.macro_chords.write().unwrap().insert((0, 0x75), vec![]);
        assert!(!shared.needs_mouse());
        shared.macro_chords.write().unwrap().insert((0, 6), vec![("(?i)silver".into(), "m1".into())]);
        assert!(shared.needs_mouse());
        let silver = || game("Silver Palace on GeForce NOW");
        assert!(silver().is_gfn_session());
        assert_eq!(
            shared.side_button((0, 6), silver),
            Some(HotkeyEvent::Macro { ids: vec!["m1".into()], address: "0x1".into() })
        );
        assert_eq!(shared.side_button((0, 6), || game("Other on GeForce NOW")), None);
        assert_eq!(shared.side_button((0, 6), || Window { title: "Silver".into(), ..Window::default() }), None);
        shared.macro_blocked.store(true, Ordering::SeqCst);
        assert_eq!(shared.side_button((0, 6), silver), None);
    }

    /// Presses real side buttons, so it runs only when asked for:
    /// GFN_FLOW_TEST_INPUT=1 cargo test -p gfn-windows live_side -- --ignored
    #[test]
    #[ignore]
    fn live_side_buttons_reach_the_listener() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, mouse_event};
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let hotkeys = Hotkeys::start(BTreeMap::new(), move |event| tx.lock().unwrap().send(event).unwrap()).unwrap();
        let press = |button: i32| unsafe {
            mouse_event(MOUSEEVENTF_XDOWN, 0, 0, button, 0);
            mouse_event(MOUSEEVENTF_XUP, 0, 0, button, 0);
        };
        let wait = || std::thread::sleep(Duration::from_millis(150));
        hotkeys.set_capturing(true);
        wait();
        press(1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), HotkeyEvent::Captured((0, 5)));
        hotkeys.shared.mouse_actions.write().unwrap().insert((0, 6), "picker".into());
        hotkeys.set_capturing(false);
        wait();
        press(2);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), HotkeyEvent::Action("picker".into()));
        wait();
        assert_eq!(hotkeys.shared.mouse_taken.load(Ordering::SeqCst), 0);
        assert!(rx.try_recv().is_err());
        hotkeys.close();
    }
}
