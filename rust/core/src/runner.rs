//! Cancellable, focus-pinned macro playback, independent of how input reaches the OS.

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::detection::{Window, gfn_app_class, map_point};
use crate::keys::{self, key_codes};
use crate::library::{Macro, Secrets, validate};
use crate::profiles::Profile;
use crate::steps::{Action, parse_step};
use crate::{Error, Result};

/// Input delivery for one platform. Keys are Linux evdev codes, the stored macro format.
pub trait Device: Send + Sync {
    fn active_window(&self) -> Result<Window>;
    /// Send key events in order; `delay_ms` between events, 0 sends them together.
    fn keys(&self, events: &[(u16, bool)], delay_ms: u64) -> Result<()>;
    fn button(&self, button: u8, pressed: bool) -> Result<()>;
    fn wheel(&self, dx: i32, dy: i32) -> Result<()>;
    /// Move the pointer to a screen point with real input.
    fn pointer_to(&self, x: i32, y: i32) -> Result<()>;
    fn type_text(&self, text: &str, delay_ms: i64) -> Result<()>;
    /// How long a game stream needs after a focus change before it takes input.
    fn focus_settle_ms(&self) -> u64 {
        0
    }
    /// Pause between moving the pointer and pressing, and around the press.
    fn click_delay_ms(&self) -> u64 {
        25
    }
}

/// Shared stop / pause signal for a running macro.
#[derive(Default)]
pub struct Cancel {
    state: Mutex<(bool, bool)>, // (cancelled, paused)
    changed: Condvar,
}

impl Cancel {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancel(&self) {
        self.state.lock().unwrap().0 = true;
        self.changed.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.lock().unwrap().0
    }

    pub fn set_paused(&self, paused: bool) {
        self.state.lock().unwrap().1 = paused;
        self.changed.notify_all();
    }

    pub fn is_paused(&self) -> bool {
        self.state.lock().unwrap().1
    }

    /// Sleep up to `duration`; true when cancelled meanwhile.
    pub fn sleep(&self, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        let mut state = self.state.lock().unwrap();
        loop {
            if state.0 {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self.changed.wait_timeout(state, deadline - now).unwrap().0;
        }
    }

    /// Block while paused; Err when cancelled.
    pub fn wait_while_paused(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        while state.1 && !state.0 {
            state = self.changed.wait(state).unwrap();
        }
        if state.0 { Err(Error::Cancelled) } else { Ok(()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub index: usize,
    pub total: usize,
    pub iteration: i64,
    pub repeat: i64,
    pub action: &'static str,
}

/// Linux codes of Ctrl+A, then Backspace: clears a text field independent of layout.
const CLEAR_FIELD: [(u16, bool); 6] =
    [(keys::LEFTCTRL, true), (keys::A, true), (keys::A, false), (keys::LEFTCTRL, false), (keys::BACKSPACE, true), (keys::BACKSPACE, false)];

pub struct Runner<'a> {
    device: &'a dyn Device,
    verify: Box<dyn Fn() -> Result<Window> + 'a>,
    progress: Box<dyn FnMut(Progress) + 'a>,
    pub cancel: Arc<Cancel>,
    pub completed: u64,
    held_keys: BTreeSet<u16>,
    held_buttons: BTreeSet<u8>,
    /// xorshift state for the random delay.
    rng: std::cell::Cell<u64>,
}

/// A nonzero seed from the clock and the stack address.
fn seed() -> u64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let local = 0u8;
    (nanos ^ (&local as *const u8 as u64).rotate_left(32)) | 1
}

/// The legacy login's own timing: long waits are shortened, as in the original worker.
fn legacy_wait(profile_name: &str, ms: i64) -> u64 {
    if ms >= 2000 {
        1000
    } else if ms >= 1000 {
        500
    } else if profile_name == "이환" && (ms == 300 || ms == 400) {
        250
    } else {
        100
    }
}

impl<'a> Runner<'a> {
    pub fn new(
        device: &'a dyn Device,
        verify: impl Fn() -> Result<Window> + 'a,
        progress: impl FnMut(Progress) + 'a,
        cancel: Arc<Cancel>,
    ) -> Self {
        Runner {
            device,
            verify: Box::new(verify),
            progress: Box::new(progress),
            cancel,
            completed: 0,
            held_keys: BTreeSet::new(),
            held_buttons: BTreeSet::new(),
            rng: std::cell::Cell::new(seed()),
        }
    }

    /// `milliseconds` moved by a random amount of up to `percent` either way.
    pub fn vary(&self, milliseconds: u64, percent: i64) -> u64 {
        if percent <= 0 || milliseconds == 0 {
            return milliseconds;
        }
        let mut x = self.rng.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng.set(x);
        let unit = (x >> 11) as f64 / (1u64 << 53) as f64; // [0, 1)
        let factor = 1.0 + (unit * 2.0 - 1.0) * percent.min(50) as f64 / 100.0;
        (milliseconds as f64 * factor).round() as u64
    }

    pub fn check(&self) -> Result<Window> {
        self.cancel.wait_while_paused()?;
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        (self.verify)()
    }

    /// Wait, checking focus throughout rather than only afterwards.
    pub fn wait(&self, milliseconds: u64) -> Result<()> {
        let mut remaining = Duration::from_millis(milliseconds);
        while !remaining.is_zero() {
            self.check()?;
            let chunk = remaining.min(Duration::from_millis(100));
            if self.cancel.sleep(chunk) {
                return Err(Error::Cancelled);
            }
            remaining -= chunk;
        }
        Ok(())
    }

    fn sleep(&self, milliseconds: u64) -> Result<()> {
        if self.cancel.sleep(Duration::from_millis(milliseconds)) { Err(Error::Cancelled) } else { Ok(()) }
    }

    /// The active window must still be `original` and large enough for a game.
    pub fn verify_window(&self, original: &Window) -> Result<Window> {
        let current = self.device.active_window()?;
        if current.address.is_empty() || current.address != original.address {
            return Err(Error::msg("The active window changed, so input stopped."));
        }
        if current.width < 640 || current.height < 360 {
            return Err(Error::msg("The GFN window is too small, so input stopped."));
        }
        Ok(current)
    }

    fn click(&self, window: &Window, profile: &Profile, x: i64, y: i64) -> Result<()> {
        let current = self.verify_window(window)?;
        let (px, py) = map_point(&current, profile.ref_width, profile.ref_height, x, y);
        if !(current.x <= px && px < current.x + current.width && current.y <= py && py < current.y + current.height) {
            return Err(Error::msg("Macro point is outside the game window."));
        }
        let delay = self.device.click_delay_ms();
        self.device.pointer_to(px, py)?;
        // Let the stream deliver the move before the press, so the press lands on it.
        std::thread::sleep(Duration::from_millis(delay));
        self.verify_window(&current)?;
        self.device.button(0, true)?;
        std::thread::sleep(Duration::from_millis(delay));
        self.device.button(0, false)?;
        std::thread::sleep(Duration::from_millis(delay));
        Ok(())
    }

    fn clear_field(&self) -> Result<()> {
        self.device.keys(&CLEAR_FIELD, 10)?;
        std::thread::sleep(Duration::from_millis(50));
        Ok(())
    }

    fn chord(&self, codes: &[u16]) -> Result<()> {
        let mut events: Vec<(u16, bool)> = codes.iter().map(|c| (*c, true)).collect();
        events.extend(codes.iter().rev().map(|c| (*c, false)));
        // One call always releases every key before checking cancellation.
        self.device.keys(&events, 10)
    }

    fn type_chunks(&self, text: &str, delay: i64) -> Result<()> {
        // Keep each burst short enough for prompt cancellation.
        let chars: Vec<char> = text.chars().collect();
        for chunk in chars.chunks(16) {
            self.check()?;
            self.device.type_text(&chunk.iter().collect::<String>(), delay)?;
        }
        Ok(())
    }

    /// Release the keys and buttons this run is holding, even after a failure.
    pub fn release_inputs(&mut self) -> Result<()> {
        let mut failure = None;
        if !self.held_keys.is_empty() {
            let events: Vec<(u16, bool)> = self.held_keys.iter().map(|c| (*c, false)).collect();
            if let Err(error) = self.device.keys(&events, 0) {
                failure = Some(error);
            }
        }
        self.held_keys.clear();
        for button in std::mem::take(&mut self.held_buttons) {
            if let Err(error) = self.device.button(button, false) {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    /// Play `m` resolved to `profile`. `full` plays a login past its login-only cutoff.
    pub fn run(&mut self, m: &Macro, profile: &Profile, secrets: &dyn Secrets, type_delay: i64, step_delay: i64, full: bool) -> Result<()> {
        let result = self.execute(m, profile, secrets, type_delay, step_delay, full);
        let released = self.release_inputs();
        result.and(released)
    }

    fn execute(&mut self, m: &Macro, profile: &Profile, secrets: &dyn Secrets, type_delay: i64, step_delay: i64, full: bool) -> Result<()> {
        validate(m)?;
        self.check()?;
        if !m.source_profile.is_empty() {
            self.wait(self.device.focus_settle_ms())?;
            return self.legacy(m, profile, secrets, type_delay, step_delay, full || m.kind == "normal");
        }
        let mut steps: &[String] = &m.steps;
        if m.is_login() && !full && m.login_limit > 0 {
            steps = &steps[..m.login_limit as usize];
        }
        let parsed: Vec<Action> = steps.iter().map(|s| parse_step(s)).collect::<Result<_>>()?;
        let mut password: Option<String> = None;
        if parsed.contains(&Action::Id) && profile.user.is_empty() {
            return Err(Error::msg("Save the game account in the editor first."));
        }
        if parsed.contains(&Action::Pw) {
            password = Some(secrets.get(&profile.credential_key)?);
        }
        self.wait(self.device.focus_settle_ms())?; // Focus is checked throughout the wait.
        let total = parsed.len();
        for iteration in 0..m.repeat {
            let mut cleared = false;
            for (index, action) in parsed.iter().enumerate() {
                let window = self.check()?;
                (self.progress)(Progress { index: index + 1, total, iteration: iteration + 1, repeat: m.repeat, action: action.kind() });
                match action {
                    Action::Wait(ms) => self.wait(self.vary(*ms as u64, m.jitter))?,
                    Action::Click(x, y) => {
                        self.click(&window, profile, *x, *y)?;
                        cleared = false;
                    }
                    Action::Move(x, y) => {
                        let (px, py) = map_point(&window, profile.ref_width, profile.ref_height, *x, *y);
                        self.device.pointer_to(px, py)?;
                    }
                    Action::Down(code) => {
                        self.held_keys.insert(*code);
                        self.device.keys(&[(*code, true)], 0)?;
                    }
                    Action::Up(code) => {
                        self.device.keys(&[(*code, false)], 0)?;
                        self.held_keys.remove(code);
                    }
                    Action::Button(button, pressed) => {
                        if *pressed {
                            self.held_buttons.insert(*button);
                        }
                        self.device.button(*button, *pressed)?;
                        if !*pressed {
                            self.held_buttons.remove(button);
                        }
                    }
                    Action::Wheel(dx, dy) => self.device.wheel(*dx, *dy)?,
                    Action::Id | Action::Pw => {
                        if !cleared {
                            self.clear_field()?;
                        }
                        self.check()?;
                        let text = if *action == Action::Id {
                            profile.user.clone()
                        } else {
                            match &password {
                                Some(p) => p.clone(),
                                None => secrets.get(&profile.credential_key)?,
                            }
                        };
                        if text.is_empty() {
                            return Err(Error::msg("Set an account and keyring credential in the editor."));
                        }
                        self.type_chunks(&text, type_delay)?;
                        cleared = false;
                    }
                    Action::Text(text) => {
                        self.type_chunks(text, type_delay)?;
                        cleared = false;
                    }
                    Action::Clear => {
                        self.clear_field()?;
                        cleared = true;
                    }
                    Action::Tab | Action::Enter | Action::ShiftTab | Action::Key(_) => {
                        let codes = match action {
                            Action::Key(codes) => codes.clone(),
                            Action::Tab => vec![keys::TAB],
                            Action::Enter => vec![keys::ENTER],
                            _ => vec![keys::LEFTSHIFT, keys::TAB],
                        };
                        self.chord(&codes)?;
                        cleared = false;
                    }
                }
                self.completed += 1;
                self.wait(self.vary(m.step_delay as u64, m.jitter))?;
            }
            self.release_inputs()?;
            if iteration + 1 < m.repeat {
                self.wait(self.vary(m.repeat_delay as u64, m.jitter))?;
            }
        }
        let _ = step_delay;
        Ok(())
    }

    /// Imported AutoHotkey logins keep their original worker's behavior until edited.
    fn legacy(&mut self, m: &Macro, profile: &Profile, secrets: &dyn Secrets, type_delay: i64, step_delay: i64, full: bool) -> Result<()> {
        let steps = &profile.steps;
        let total = if full {
            steps.len()
        } else {
            steps
                .iter()
                .position(|s| s.strip_prefix("wait:").and_then(|v| v.trim().parse::<i64>().ok()).is_some_and(|ms| ms >= 2000))
                .unwrap_or(steps.len())
        };
        let type_delay = type_delay.max(0);
        let step_delay = step_delay.max(0) as u64;
        for iteration in 0..m.repeat {
            let window = self.device.active_window()?;
            if !gfn_app_class(&window.window_class) {
                return Err(Error::msg("The active window is not recognized as the GFN app."));
            }
            if window.width <= 0 || window.height <= 0 {
                return Err(Error::msg("The active window size could not be read."));
            }
            if profile.user.is_empty() {
                return Err(Error::msg("Save the game account in the editor first."));
            }
            let password = secrets.get(&profile.credential_key)?;
            let mut cleared = false;
            for (index, step) in steps.iter().enumerate() {
                self.check()?;
                if index < total {
                    let kind = step.split(':').next().unwrap_or("");
                    let action = parse_step(step).map(|a| a.kind()).unwrap_or(if kind == "key" { "key" } else { "wait" });
                    (self.progress)(Progress { index: index + 1, total, iteration: iteration + 1, repeat: m.repeat, action });
                }
                if let Some(value) = step.strip_prefix("wait:") {
                    let ms: i64 = value.trim().parse().map_err(|_| Error::msg(format!("Unsupported step: {step}")))?;
                    if !full && ms >= 2000 {
                        break;
                    }
                    self.sleep(legacy_wait(&profile.name, ms))?;
                    if index < total {
                        self.completed += 1;
                    }
                    continue;
                }
                let current = self.verify_window(&window)?;
                match step.as_str() {
                    "id" | "pw" => {
                        if !cleared {
                            self.clear_field()?;
                        }
                        let text = if step == "id" { &profile.user } else { &password };
                        self.device.type_text(text, type_delay)?;
                        cleared = false;
                    }
                    "clear" => {
                        self.clear_field()?;
                        cleared = true;
                    }
                    "tab" => self.chord(&[keys::TAB])?,
                    "enter" => self.chord(&[keys::ENTER])?,
                    "shifttab" => self.device.keys(&[(42, true), (15, true), (15, false), (42, false)], 10)?,
                    _ => {
                        if let Some(coords) = step.strip_prefix("click:") {
                            let (x, y) = coords.split_once(',').ok_or_else(|| Error::msg(format!("Unsupported step: {step}")))?;
                            let parse = |v: &str| v.trim().parse::<i64>().map_err(|_| Error::msg(format!("Unsupported step: {step}")));
                            self.click(&current, profile, parse(x)?, parse(y)?)?;
                        } else if let Some(name) = step.strip_prefix("key:") {
                            let code = match name.trim_matches(['{', '}']).to_lowercase().as_str() {
                                "escape" | "esc" => 1,
                                "tab" => 15,
                                "enter" | "return" => 28,
                                "f2" => 60,
                                "delete" => 111,
                                other => return Err(Error::msg(format!("Unsupported key input: {other}"))),
                            };
                            self.chord(&[code])?;
                        } else {
                            return Err(Error::msg(format!("Unsupported step: {step}")));
                        }
                        cleared = false;
                    }
                }
                if matches!(step.as_str(), "tab" | "enter" | "shifttab") {
                    cleared = false;
                }
                if index < total {
                    self.completed += 1;
                }
                self.sleep(step_delay)?;
            }
            if iteration + 1 < m.repeat {
                self.wait(m.repeat_delay as u64)?;
            }
        }
        Ok(())
    }
}

/// Key codes for an action, for callers that only need to know a chord is valid.
pub fn chord_codes(chord: &str) -> Result<Vec<u16>> {
    key_codes(chord)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::new_macro;

    #[derive(Default)]
    struct Fake {
        log: Mutex<Vec<String>>,
        window: Window,
    }

    impl Device for Fake {
        fn active_window(&self) -> Result<Window> {
            Ok(self.window.clone())
        }
        fn keys(&self, events: &[(u16, bool)], _delay: u64) -> Result<()> {
            self.log.lock().unwrap().push(format!("keys {events:?}"));
            Ok(())
        }
        fn button(&self, button: u8, pressed: bool) -> Result<()> {
            self.log.lock().unwrap().push(format!("button {button} {pressed}"));
            Ok(())
        }
        fn wheel(&self, dx: i32, dy: i32) -> Result<()> {
            self.log.lock().unwrap().push(format!("wheel {dx} {dy}"));
            Ok(())
        }
        fn pointer_to(&self, x: i32, y: i32) -> Result<()> {
            self.log.lock().unwrap().push(format!("pointer {x} {y}"));
            Ok(())
        }
        fn type_text(&self, text: &str, _delay: i64) -> Result<()> {
            self.log.lock().unwrap().push(format!("type {text}"));
            Ok(())
        }
        fn click_delay_ms(&self) -> u64 {
            0
        }
    }

    struct NoSecrets;
    impl Secrets for NoSecrets {
        fn get(&self, _: &str) -> Result<String> {
            Ok("pw".into())
        }
        fn store(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    fn game_window() -> Window {
        Window { address: "a".into(), title: "Game".into(), window_class: "geforcenow".into(), x: 0, y: 0, width: 1920, height: 1080 }
    }

    fn profile_of(m: &Macro, user: &str) -> Profile {
        Profile { name: m.game.clone(), title_re: m.title_re.clone(), user: user.into(), credential_key: "k".into(), ref_width: m.ref_width, ref_height: m.ref_height, steps: m.steps.clone() }
    }

    #[test]
    fn plays_actions_and_releases_held_input() {
        let device = Fake { window: game_window(), ..Default::default() };
        let mut m = new_macro("normal").unwrap();
        m.game = "Game".into();
        m.title_re = "game".into();
        m.step_delay = 0;
        m.steps = vec!["click:960,540".into(), "down:A".into(), "button:Right,1".into(), "key:Ctrl+A".into(), "wheel:0,1".into()];
        let mut seen = Vec::new();
        {
            let mut runner = Runner::new(&device, || Ok(game_window()), |p| seen.push(p.action), Cancel::new());
            runner.run(&m, &profile_of(&m, ""), &NoSecrets, 20, 15, false).unwrap();
            assert_eq!(runner.completed, 5);
        }
        assert_eq!(seen, vec!["click", "down", "button", "key", "wheel"]);
        let log = device.log.lock().unwrap();
        assert_eq!(log[0], "pointer 960 540");
        assert!(log.contains(&"keys [(29, true), (30, true), (30, false), (29, false)]".to_string()));
        // Held A and right button are released at the end of the repeat.
        assert!(log.contains(&"keys [(30, false)]".to_string()));
        assert!(log.contains(&"button 1 false".to_string()));
    }

    #[test]
    fn random_delay_stays_within_its_share() {
        let device = Fake { window: game_window(), ..Default::default() };
        let runner = Runner::new(&device, || Ok(game_window()), |_| {}, Cancel::new());
        assert_eq!(runner.vary(500, 0), 500);
        assert_eq!(runner.vary(0, 30), 0);
        let values: Vec<u64> = (0..2000).map(|_| runner.vary(1000, 20)).collect();
        assert!(values.iter().all(|v| (800..=1200).contains(v)), "{values:?}");
        // Spread over the range, not stuck at one value.
        assert!(values.iter().any(|v| *v < 900) && values.iter().any(|v| *v > 1100));
        assert!((0..500).map(|_| runner.vary(1000, 90)).all(|v| (500..=1500).contains(&v)), "capped at 50%");
    }

    #[test]
    fn login_types_credentials_after_clearing() {
        let device = Fake { window: game_window(), ..Default::default() };
        let mut m = new_macro("login").unwrap();
        m.game = "Game".into();
        m.title_re = "game".into();
        m.step_delay = 0;
        let mut runner = Runner::new(&device, || Ok(game_window()), |_| {}, Cancel::new());
        runner.run(&m, &profile_of(&m, "me"), &NoSecrets, 20, 15, false).unwrap();
        let log = device.log.lock().unwrap();
        assert_eq!(log.iter().filter(|l| l.starts_with("type")).cloned().collect::<Vec<_>>(), vec!["type me", "type pw"]);
    }

    #[test]
    fn missing_account_is_an_error() {
        let device = Fake { window: game_window(), ..Default::default() };
        let mut m = new_macro("login").unwrap();
        m.game = "Game".into();
        m.title_re = "game".into();
        let mut runner = Runner::new(&device, || Ok(game_window()), |_| {}, Cancel::new());
        let error = runner.run(&m, &profile_of(&m, ""), &NoSecrets, 20, 15, false).unwrap_err();
        assert_eq!(error.to_string(), "Save the game account in the editor first.");
    }

    #[test]
    fn cancel_stops_a_wait() {
        let device = Fake { window: game_window(), ..Default::default() };
        let mut m = new_macro("normal").unwrap();
        m.game = "Game".into();
        m.title_re = "game".into();
        m.steps = vec!["wait:600000".into()];
        let cancel = Cancel::new();
        let stopper = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            stopper.cancel();
        });
        let started = Instant::now();
        let mut runner = Runner::new(&device, || Ok(game_window()), |_| {}, cancel);
        assert_eq!(runner.run(&m, &profile_of(&m, ""), &NoSecrets, 20, 15, false), Err(Error::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn focus_loss_stops_playback() {
        let device = Fake { window: game_window(), ..Default::default() };
        let mut m = new_macro("normal").unwrap();
        m.game = "Game".into();
        m.title_re = "game".into();
        let mut runner = Runner::new(&device, || Err(Error::msg("Game focus changed.")), |_| {}, Cancel::new());
        assert_eq!(runner.run(&m, &profile_of(&m, ""), &NoSecrets, 20, 15, false).unwrap_err().to_string(), "Game focus changed.");
    }
}
