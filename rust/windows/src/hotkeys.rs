//! App shortcuts. Open/stop, VPN and anti-AFK are global (RegisterHotKey). The hotspot key and
//! per-macro keys are watched by a low-level keyboard hook, only while a GFN game is in front,
//! so they may use F12 and they never take a key away from other apps.
//!
//! RegisterHotKey knows no mouse buttons, so a side button used as any of these shortcuts comes
//! from a low-level mouse hook. That hook sees every mouse move, so it is installed only while a
//! side button is in use or a shortcut field waits for one.
//!
//! The same hooks replace inputs (gfn_core::remap) in a focused GFN game: the pressed input is
//! taken and its replacement sent for as long as it is held.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use gfn_core::settings::{Chord, SHORTCUT_ACTIONS, is_mouse_chord, shortcut_chord, valid};
use gfn_core::detection::{Window, gfn_app_class};
use gfn_core::remap::{self, Input, Rule};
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

use crate::input::{emit, evdev_code, input_packet, key_packet, keyboard_modifiers};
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
    /// Any key, key combination or side button, for an input replacement ("key:Ctrl+C").
    CapturedInput(String),
    /// A replaced input that opens the popup was released.
    OpenWindow,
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
    /// The input replacements in effect.
    rules: RwLock<Vec<Rule>>,
    /// Every app shortcut in effect; none of them is ever replaced.
    app_chords: RwLock<HashSet<Chord>>,
    /// Replacements whose input is held down now.
    held_rules: Mutex<Vec<Rule>>,
    /// The next key or side button is wanted by an input replacement field.
    capture_input: AtomicBool,
    /// Keys taken while `capture_input` waited, until their release.
    capture_held: Mutex<Vec<u16>>,
}

/// What the keyboard hook does with a key.
#[derive(Debug, PartialEq, Eq)]
enum Taken {
    No,
    Yes,
    /// Taken, and the capture is complete.
    Captured(String),
}

impl Shared {
    fn needs_mouse(&self) -> bool {
        self.capturing.load(Ordering::SeqCst)
            || self.mouse_taken.load(Ordering::SeqCst) != 0
            || !self.mouse_actions.read().unwrap().is_empty()
            || self.hotspot.lock().unwrap().is_some_and(is_mouse_chord)
            || self.macro_chords.read().unwrap().keys().any(|c| is_mouse_chord(*c))
            || self.rules.read().unwrap().iter().any(|r| matches!(r.from, Input::Button(_)))
            || self.held_rules.lock().unwrap().iter().any(|r| matches!(r.from, Input::Button(_)))
    }

    /// While an input replacement field waits: one key with the modifiers held before it, or a
    /// modifier pressed and released alone. Releases are taken too, even once the wait is over.
    /// `pressed` tells the modifiers (Alt=1|Ctrl=2|Shift=4) that Windows knows to be down: the
    /// wait may have begun after them, or the hook may have missed them.
    fn capture_key(&self, code: u16, down: bool, pressed: impl FnOnce() -> u32) -> Taken {
        let waiting = self.capture_input.load(Ordering::SeqCst);
        let mut held = self.capture_held.lock().unwrap();
        let known = held.contains(&code);
        if !down {
            if !known {
                return Taken::No;
            }
            let modifiers: Vec<u16> = held.clone();
            held.retain(|c| *c != code);
            if waiting && remap::is_modifier(code) {
                self.capture_input.store(false, Ordering::SeqCst);
                return Taken::Captured(remap::key_text(&modifiers));
            }
            return Taken::Yes;
        }
        if known {
            return Taken::Yes; // It repeats.
        }
        if !waiting {
            return Taken::No;
        }
        held.push(code);
        if remap::is_modifier(code) || key_packet(code, true).is_err() {
            return Taken::Yes;
        }
        self.capture_input.store(false, Ordering::SeqCst);
        let mut chord: Vec<u16> = held.iter().copied().filter(|c| remap::is_modifier(*c)).collect();
        let pressed = pressed();
        for (mask, left, right) in [(1, 56, 100), (4, 42, 54), (2, 29, 97)] {
            if pressed & mask != 0 && !chord.contains(&left) && !chord.contains(&right) {
                chord.insert(0, left);
            }
        }
        chord.truncate(4); // More do not fit beside the key (keys::key_codes).
        chord.push(code);
        Taken::Captured(remap::key_text(&chord))
    }

    /// The replacement for a press of `from`, whose shortcut chord would be `chord`.
    fn rule_for(&self, from: Input, chord: Chord, window: impl FnOnce() -> Window) -> Option<Rule> {
        if !self.rules.read().ok()?.iter().any(|r| r.from == from)
            || self.capturing.load(Ordering::Relaxed)
            || self.macro_blocked.load(Ordering::Relaxed)
            || self.app_chords.read().ok()?.contains(&chord)
        {
            return None;
        }
        let window = window();
        if !window.is_gfn_session() {
            return None;
        }
        self.rules.read().ok()?.iter().find(|r| r.applies(from, &window.title)).cloned()
    }

    /// Press the replacement of `from`; false leaves the input to the game.
    fn press_rule(&self, rule: Rule) -> bool {
        if send(&rule.to, true).is_err() {
            let _ = send(&rule.to, false);
            return false;
        }
        self.held_rules.lock().unwrap().push(rule);
        true
    }

    /// A key that is held as a replacement repeats: so does the key it turned into.
    fn repeat_rule(&self, from: Input) -> bool {
        let last = self.held_rules.lock().unwrap().iter().find(|r| r.from == from).map(|r| r.to.last().copied());
        // The lock is free again: Windows may run the hook for the sent key inside this call.
        if let Some(Some(key @ Input::Key(code))) = last
            && !remap::is_modifier(code)
        {
            let _ = send(&[key], true);
        }
        last.is_some()
    }

    /// Release the replacement of `from`, wherever the focus is by now.
    fn release_rule(&self, from: Input) -> Option<Rule> {
        let rule = {
            let mut held = self.held_rules.lock().unwrap();
            held.iter().position(|r| r.from == from).map(|i| held.remove(i))?
        };
        let _ = send(&rule.to, false);
        Some(rule)
    }

    fn release_all(&self) {
        let held: Vec<Input> = self.held_rules.lock().unwrap().iter().map(|r| r.from).collect();
        for from in held {
            self.release_rule(from);
        }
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

/// The window in front; a test names its own instead.
fn front_window() -> Window {
    #[cfg(test)]
    if let Some(window) = tests::FRONT.lock().unwrap().clone() {
        return window;
    }
    active_window()
}

/// Press `inputs` in order, or release them in reverse.
fn send(inputs: &[Input], down: bool) -> Result<()> {
    let mut packets = inputs.iter().map(|i| input_packet(*i, down)).collect::<Result<Vec<_>>>()?;
    if !down {
        packets.reverse();
    }
    emit(&packets)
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
            let down = event.flags & 0x80 == 0;
            let vk = event.vkCode;
            let code = evdev_code(vk, event.scanCode, event.flags);
            // A waiting field also takes keys that another program sends, such as a mouse or
            // keyboard tool. VK_PACKET is typed text, not a key.
            if let Some(code) = code.filter(|_| vk != 0xe7) {
                match state.shared.capture_key(code, down, keyboard_modifiers) {
                    Taken::No => {}
                    Taken::Yes => return 1,
                    Taken::Captured(input) => {
                        (state.sink)(HotkeyEvent::CapturedInput(input));
                        return 1;
                    }
                }
            }
            if event.flags & 0x12 == 0 || ignored_flags() == 0 {
                if state.swallowed.load(Ordering::Relaxed) == vk && vk != 0 {
                    // The game never saw this key go down, so it must not see it repeat or go up.
                    if !down {
                        state.swallowed.store(0, Ordering::Relaxed);
                    }
                    return 1;
                }
                if let Some(code) = code {
                    let from = Input::Key(code);
                    if down && state.shared.repeat_rule(from) {
                        return 1;
                    }
                    if !down && let Some(rule) = state.shared.release_rule(from) {
                        if rule.show_window {
                            (state.sink)(HotkeyEvent::OpenWindow);
                        }
                        return 1;
                    }
                }
                if down {
                    if let Some(event) = macro_target(state, vk) {
                        state.swallowed.store(vk, Ordering::Relaxed);
                        (state.sink)(event);
                        return 1;
                    }
                    if let Some(code) = code
                        && let Some(rule) = state.shared.rule_for(Input::Key(code), (keyboard_modifiers(), vk), front_window)
                        && state.shared.press_rule(rule)
                    {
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

/// Debug builds: GFN_FLOW_TEST_INPUT lets the keys and side buttons of a test drive (SendInput) count.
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
                let from = Input::Button(2 + button as u8);
                let chord = (keyboard_modifiers(), key);
                if message == WM_XBUTTONUP {
                    // The app under the pointer never saw the press, so it must not see the release.
                    if state.shared.mouse_taken.fetch_and(!bit, Ordering::SeqCst) & bit != 0 {
                        if state.shared.release_rule(from).is_some_and(|r| r.show_window) {
                            (state.sink)(HotkeyEvent::OpenWindow);
                        }
                        unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_MOUSE_HOOK, 0, 0) };
                        return 1;
                    }
                } else if state.shared.capture_input.swap(false, Ordering::SeqCst) {
                    state.shared.mouse_taken.fetch_or(bit, Ordering::SeqCst);
                    (state.sink)(HotkeyEvent::CapturedInput(remap::button_text(2 + button as u8)));
                    return 1;
                } else if let Some(event) = state.shared.side_button(chord, front_window) {
                    state.shared.mouse_taken.fetch_or(bit, Ordering::SeqCst);
                    (state.sink)(event);
                    return 1;
                } else if let Some(rule) = state.shared.rule_for(from, chord, front_window)
                    && state.shared.press_rule(rule)
                {
                    state.shared.mouse_taken.fetch_or(bit, Ordering::SeqCst);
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
                    // Another app may hold the calibration key; that is no reason to lose the user's shortcuts.
                    None if !partial && *chord != CALIBRATION_CHORD => {
                        return Err(Error::msg("That shortcut is already in use or reserved by Windows."));
                    }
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
        *shared.app_chords.write().unwrap() = desired.keys().chain(mouse.keys()).copied().chain(hotspot).collect();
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
                thread_shared.release_all();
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

    pub fn set_rules(&self, rules: Vec<Rule>) {
        *self.shared.rules.write().unwrap() = rules;
        self.update_mouse_hook();
    }

    /// While `on`, shortcuts arrive as Captured, side buttons included. With `any_input` the next
    /// key or side button arrives as CapturedInput instead, whatever it is.
    pub fn set_capturing(&self, on: bool, any_input: bool) {
        self.shared.capturing.store(on, Ordering::SeqCst);
        self.shared.capture_input.store(on && any_input, Ordering::SeqCst);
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

    pub(super) static FRONT: Mutex<Option<Window>> = Mutex::new(None);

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

    #[test]
    fn replacements_apply_in_gfn_games_only() {
        let shared = Shared::default();
        let rule = |from, to: Input, title_re: &str| Rule { from, to: vec![to], title_re: title_re.into(), show_window: false };
        let (q, side) = (Input::Key(16), Input::Button(3));
        *shared.rules.write().unwrap() = vec![rule(q, Input::Key(17), "(?i)silver")];
        assert!(!shared.needs_mouse());
        shared.rules.write().unwrap().push(rule(side, Input::Button(0), ""));
        assert!(shared.needs_mouse());
        let silver = || game("Silver Palace on GeForce NOW");
        let other = || game("Other on GeForce NOW");
        assert_eq!(shared.rule_for(q, (0, 0x51), silver).unwrap().to, vec![Input::Key(17)]);
        assert_eq!(shared.rule_for(q, (0, 0x51), other), None);
        assert_eq!(shared.rule_for(side, (0, 5), other).unwrap().to, vec![Input::Button(0)]);
        assert_eq!(shared.rule_for(side, (0, 5), Window::default), None);
        assert_eq!(shared.rule_for(side, (0, 5), || game("GeForce NOW")), None);
        // An app shortcut is never replaced; neither is anything while a macro plays or records.
        shared.app_chords.write().unwrap().insert((0, 5));
        assert_eq!(shared.rule_for(side, (0, 5), other), None);
        assert!(shared.rule_for(side, (2, 5), other).is_some());
        shared.macro_blocked.store(true, Ordering::SeqCst);
        assert_eq!(shared.rule_for(q, (0, 0x51), silver), None);
    }

    #[test]
    fn captures_keys_with_their_modifiers() {
        let shared = Shared::default();
        assert_eq!(shared.capture_key(30, true, || 0), Taken::No);
        let wait = || shared.capture_input.store(true, Ordering::SeqCst);
        wait();
        assert_eq!(shared.capture_key(30, false, || 0), Taken::No); // Pressed before the wait began.
        assert_eq!(shared.capture_key(29, true, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(29, true, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(46, true, || 0), Taken::Captured("key:Ctrl+C".into()));
        assert_eq!(shared.capture_key(46, true, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(46, false, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(29, false, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(29, true, || 0), Taken::No); // The wait is over.
        wait();
        // As the hook sees a real Ctrl+Q.
        let (ctrl, q) = (evdev_code(0xa2, 0x1d, 0).unwrap(), evdev_code(0x51, 0x10, 0).unwrap());
        assert_eq!(shared.capture_key(ctrl, true, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(q, true, || 0), Taken::Captured("key:Ctrl+Q".into()));
        assert_eq!(shared.capture_key(q, false, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(ctrl, false, || 0), Taken::Yes);
        wait();
        assert_eq!(shared.capture_key(42, true, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(42, false, || 0), Taken::Captured("key:Shift".into()));
        wait(); // Ctrl was down before the wait began.
        assert_eq!(shared.capture_key(q, true, || 2), Taken::Captured("key:Ctrl+Q".into()));
        assert_eq!(shared.capture_key(q, false, || 2), Taken::Yes);
        wait(); // Windows and the hook both know of Ctrl.
        assert_eq!(shared.capture_key(ctrl, true, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(q, true, || 6), Taken::Captured("key:Shift+Ctrl+Q".into()));
        assert_eq!(shared.capture_key(q, false, || 0), Taken::Yes);
        assert_eq!(shared.capture_key(ctrl, false, || 0), Taken::Yes);
        assert!(shared.capture_held.lock().unwrap().is_empty());
    }

    #[test]
    fn saved_shortcuts_survive_a_taken_calibration_key() {
        let taken = |chord: Chord, id| unsafe { RegisterHotKey(std::ptr::null_mut(), id, chord.0, chord.1) } != 0;
        let free = |id| unsafe { UnregisterHotKey(std::ptr::null_mut(), id) };
        // Held here, unless another app holds it already.
        taken(CALIBRATION_CHORD, 0xb001);
        let shared = Shared::default();
        let mut registry = Registry { mouse: MouseHook(std::ptr::null_mut()), registered: BTreeMap::new(), bound: HashMap::new(), next_id: 1 };
        let saved = |picker: &str| -> BTreeMap<String, String> {
            [("picker", picker), ("vpn", ""), ("afk", "Ctrl+Alt+Shift+F10"), ("hotspot", "")].map(|(a, l)| (a.into(), l.into())).into()
        };
        registry.apply(&shared, &saved("Ctrl+Alt+Shift+F11"), false, true).unwrap();
        let mut actions: Vec<String> = registry.bound.values().map(|(_, action)| action.clone()).collect();
        actions.sort();
        assert_eq!(actions, ["afk", "picker"]);
        // A taken shortcut of the user's own is still an error, and nothing changes.
        assert!(taken((7, 0x77), 0xb002));
        assert!(registry.apply(&shared, &saved("Ctrl+Alt+Shift+F8"), false, true).is_err());
        assert!(registry.registered.contains_key(&(7, 0x7a)));
        registry.bound.keys().for_each(|number| registry.unregister(*number));
        free(0xb001);
        free(0xb002);
    }

    /// Presses real side buttons and F13–F16, so it runs only when asked for:
    /// GFN_FLOW_TEST_INPUT=1 cargo test -p gfn-windows live_input -- --ignored
    #[test]
    #[ignore]
    fn live_input_reaches_the_listener() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, mouse_event};
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let hotkeys = Hotkeys::start(BTreeMap::new(), move |event| tx.lock().unwrap().send(event).unwrap()).unwrap();
        let press = |button: i32| unsafe {
            mouse_event(MOUSEEVENTF_XDOWN, 0, 0, button, 0);
            mouse_event(MOUSEEVENTF_XUP, 0, 0, button, 0);
        };
        let wait = || std::thread::sleep(Duration::from_millis(150));
        hotkeys.set_capturing(true, false);
        wait();
        press(1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), HotkeyEvent::Captured((0, 5)));
        hotkeys.shared.mouse_actions.write().unwrap().insert((0, 6), "picker".into());
        hotkeys.set_capturing(true, true);
        wait();
        press(2);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), HotkeyEvent::CapturedInput("button:Extra".into()));
        hotkeys.set_capturing(false, false);
        wait();
        press(2);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), HotkeyEvent::Action("picker".into()));
        wait();
        assert_eq!(hotkeys.shared.mouse_taken.load(Ordering::SeqCst), 0);
        assert!(rx.try_recv().is_err());

        // Replacements: F13 → F14, F15 → Shift+F16, a side button → F14 that opens the popup.
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, KEYEVENTF_KEYUP, keybd_event};
        *FRONT.lock().unwrap() = Some(game("Silver Palace on GeForce NOW"));
        let rule = |from, to: Vec<Input>, show_window| Rule { from, to, title_re: "(?i)silver".into(), show_window };
        let (f13, f14, f15, f16) = (Input::Key(183), Input::Key(184), Input::Key(185), Input::Key(186));
        hotkeys.set_rules(vec![
            rule(f13, vec![f14], false),
            rule(f15, vec![Input::Key(42), f16], false),
            rule(Input::Button(3), vec![f14], true),
        ]);
        wait();
        let key = |vk: u8, down: bool| unsafe { keybd_event(vk, 0, if down { 0 } else { KEYEVENTF_KEYUP }, 0) };
        let is_down = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
        // The hook works on its own thread, so give each state a moment, but only a short one.
        let becomes = |vk: i32, down: bool| {
            let started = std::time::Instant::now();
            while is_down(vk) != down {
                assert!(started.elapsed() < Duration::from_millis(250), "{vk:#x} did not become {down}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let started = std::time::Instant::now();
        for round in 0..100 {
            key(0x7c, true);
            becomes(0x7d, true);
            key(0x7c, true); // It repeats while held.
            key(0x7c, true);
            assert!(!is_down(0x7c), "the game saw the replaced key in round {round}");
            key(0x7c, false);
            becomes(0x7d, false);
        }
        eprintln!("100 replaced presses took {:?}", started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(4), "the hook is slow");
        key(0x7e, true);
        becomes(0x7f, true);
        assert!(is_down(0xa0));
        key(0x7e, false);
        becomes(0x7f, false);
        becomes(0xa0, false);
        assert!(rx.try_recv().is_err());
        unsafe { mouse_event(MOUSEEVENTF_XDOWN, 0, 0, 1, 0) };
        becomes(0x7d, true);
        unsafe { mouse_event(MOUSEEVENTF_XUP, 0, 0, 1, 0) };
        becomes(0x7d, false);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), HotkeyEvent::OpenWindow);
        // Losing the game while the key is down still releases its replacement.
        key(0x7c, true);
        becomes(0x7d, true);
        *FRONT.lock().unwrap() = Some(Window::default());
        key(0x7c, false);
        becomes(0x7d, false);
        assert!(hotkeys.shared.held_rules.lock().unwrap().is_empty());
        key(0x7c, true);
        becomes(0x7c, true); // Not replaced outside a game.
        key(0x7c, false);
        // Quitting releases what is held.
        *FRONT.lock().unwrap() = Some(game("Silver Palace on GeForce NOW"));
        key(0x7c, true);
        becomes(0x7d, true);
        hotkeys.close();
        becomes(0x7d, false);
        key(0x7c, false);
    }
}
