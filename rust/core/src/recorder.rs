//! Recording physical input into macro steps, bounded and in memory only. The platform supplies
//! a `Source` of raw events (Linux evdev codes); this module turns them into steps exactly like
//! the Python recorder: waits keep the timing, mouse buttons carry their position, drags are
//! sampled, held inputs are released on stop.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::detection::Window;
use crate::keys::code_names;
use crate::steps::BUTTONS;
use crate::Result;

/// F9 recording/playback, F10 VPN, F12 hotspot (Linux; Windows filters its own chords).
pub const RESERVED_KEYS: [u16; 3] = [67, 68, 88];
pub const CAPACITY: usize = 1000;
const TIME_LIMIT: Duration = Duration::from_secs(300);
const MAX_WAIT_MS: u128 = 600_000;

/// One raw input event: kind 1 is a key or button (value 1 down, 0 up), kind 2 relative motion
/// (code 0 x, 1 y, 6 horizontal wheel, 8 wheel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawEvent {
    pub stamp: Instant,
    pub device: u8,
    pub kind: u8,
    pub code: u16,
    pub value: i32,
}

pub trait Source {
    fn read(&mut self, timeout: Duration) -> Result<Vec<RawEvent>>;
}

/// A display text and its named values, translated by the UI (never typed characters).
pub type Hint = (String, Vec<(String, String)>);

fn safe_key_name(name: &str) -> Option<String> {
    Some(
        match name {
            "ESC" => "Esc",
            "ENTER" | "KPENTER" => "Enter",
            "TAB" => "Tab",
            "BACKSPACE" => "Backspace",
            "DELETE" => "Delete",
            "INSERT" => "Insert",
            "HOME" => "Home",
            "END" => "End",
            "PAGEUP" => "Page Up",
            "PAGEDOWN" => "Page Down",
            "UP" => "↑",
            "DOWN" => "↓",
            "LEFT" => "←",
            "RIGHT" => "→",
            "LEFTCTRL" | "RIGHTCTRL" => "Ctrl",
            "LEFTSHIFT" | "RIGHTSHIFT" => "Shift",
            "LEFTALT" | "RIGHTALT" => "Alt",
            "LEFTMETA" | "RIGHTMETA" => "Super",
            other => {
                let number: u32 = other.strip_prefix('F')?.parse().ok()?;
                return (1..=24).contains(&number).then(|| other.to_string());
            }
        }
        .to_string(),
    )
}

/// Describe the latest step without exposing typed characters or text.
pub fn action_hint(step: &str) -> Option<Hint> {
    let (kind, value) = step.split_once(':').unwrap_or((step, ""));
    let hint = |text: &str, values: Vec<(&str, String)>| {
        Some((text.to_string(), values.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
    };
    match kind {
        "wait" => None,
        "down" | "up" => {
            let state = if kind == "down" { "pressed" } else { "released" };
            match safe_key_name(value) {
                Some(key) => hint(&format!("{{key}} {state}"), vec![("key", key)]),
                None => hint(&format!("Key {state}"), vec![]),
            }
        }
        "text" => hint("Text entered", vec![]),
        "button" => match value.split_once(',') {
            Some((button, state @ ("0" | "1"))) if BUTTONS.contains(&button) => {
                let state = if state == "1" { "pressed" } else { "released" };
                hint(&format!("{{button}} mouse {state}"), vec![("button", button.to_string())])
            }
            _ => hint("Action recorded", vec![]),
        },
        "move" | "wheel" => {
            let parsed = value.split_once(',').and_then(|(x, y)| Some((x.parse::<i64>().ok()?, y.parse::<i64>().ok()?)));
            match parsed {
                Some((x, y)) => {
                    let text = if kind == "move" { "Move to {x}, {y}" } else { "Scroll ↔ {x}, ↕ {y}" };
                    hint(text, vec![("x", x.to_string()), ("y", y.to_string())])
                }
                None => hint("Action recorded", vec![]),
            }
        }
        _ => hint("Action recorded", vec![]),
    }
}

#[derive(Debug)]
struct Limit;

pub struct Timeline {
    pub steps: Vec<String>,
    last: Instant,
    capacity: usize,
    reserved: BTreeSet<u16>,
    /// Held codes in press order with their press count across devices.
    held: Vec<(u16, u32)>,
    devices: BTreeSet<(u8, u16)>,
    point: Option<(i64, i64)>,
}

fn is_button(code: u16) -> bool {
    (272..=279).contains(&code)
}

impl Timeline {
    pub fn new(start: Instant, capacity: usize, reserved: impl IntoIterator<Item = u16>) -> Self {
        Timeline {
            steps: Vec::new(),
            last: start,
            capacity,
            reserved: reserved.into_iter().collect(),
            held: Vec::new(),
            devices: BTreeSet::new(),
            point: None,
        }
    }

    fn held_count(&self, code: u16) -> u32 {
        self.held.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or(0)
    }

    fn add(&mut self, steps: Vec<String>, stamp: Instant, reserve: usize) -> std::result::Result<(), Limit> {
        let gap = stamp.saturating_duration_since(self.last).as_millis();
        let mut extra = Vec::new();
        if gap > 0 {
            extra.push(format!("wait:{}", gap.min(MAX_WAIT_MS)));
        }
        extra.extend(steps);
        // Always reserve enough room to release every held input on stop.
        if self.steps.len() + extra.len() + reserve + 1 > self.capacity {
            return Err(Limit);
        }
        self.steps.extend(extra);
        self.last = self.last.max(stamp);
        Ok(())
    }

    fn event(code: u16, down: bool) -> String {
        if is_button(code) {
            return format!("button:{},{}", BUTTONS[(code - 272) as usize], u8::from(down));
        }
        format!("{}:{}", if down { "down" } else { "up" }, code_names()[&code])
    }

    fn key(&mut self, code: u16, value: i32, stamp: Instant, device: u8, point: Option<(i64, i64)>) -> std::result::Result<(), Limit> {
        if self.reserved.contains(&code) || !(value == 0 || value == 1) {
            return Ok(());
        }
        let mouse = is_button(code);
        if !mouse && !code_names().contains_key(&code) {
            return Ok(());
        }
        let token = (device, code);
        if value == 1 {
            if self.devices.contains(&token) {
                return Ok(());
            }
            if self.held_count(code) > 0 {
                self.devices.insert(token);
                if let Some(entry) = self.held.iter_mut().find(|(c, _)| *c == code) {
                    entry.1 += 1;
                }
                return Ok(());
            }
            if mouse && point.is_none() {
                return Ok(());
            }
            let mut steps = Vec::new();
            if mouse && point != self.point {
                let (x, y) = point.unwrap_or_default();
                steps.push(format!("move:{x},{y}"));
            }
            steps.push(Self::event(code, true));
            self.add(steps, stamp, self.held.len() + 1)?;
            if mouse {
                self.point = point;
            }
            self.devices.insert(token);
            self.held.push((code, 1));
        } else if self.devices.contains(&token) {
            if self.held_count(code) == 1 {
                let mut steps = Vec::new();
                if mouse && point.is_some() && point != self.point {
                    let (x, y) = point.unwrap_or_default();
                    steps.push(format!("move:{x},{y}"));
                }
                steps.push(Self::event(code, false));
                self.add(steps, stamp, self.held.len().saturating_sub(1))?;
                if mouse && point.is_some() {
                    self.point = point;
                }
                self.held.retain(|(c, _)| *c != code);
            } else if let Some(entry) = self.held.iter_mut().find(|(c, _)| *c == code) {
                entry.1 -= 1;
            }
            self.devices.remove(&token);
        }
        Ok(())
    }

    fn movement(&mut self, point: Option<(i64, i64)>, stamp: Instant) -> std::result::Result<(), Limit> {
        if let Some((x, y)) = point.filter(|p| Some(*p) != self.point) {
            self.add(vec![format!("move:{x},{y}")], stamp, self.held.len())?;
            self.point = point;
        }
        Ok(())
    }

    fn wheel(&mut self, x: i32, y: i32, point: Option<(i64, i64)>, stamp: Instant) -> std::result::Result<(), Limit> {
        let Some((px, py)) = point else { return Ok(()) };
        let mut steps = Vec::new();
        if point != self.point {
            steps.push(format!("move:{px},{py}"));
        }
        steps.push(format!("wheel:{x},{y}"));
        self.add(steps, stamp, self.held.len())?;
        self.point = point;
        Ok(())
    }

    fn holds_button(&self) -> bool {
        self.held.iter().any(|(c, _)| is_button(*c))
    }

    pub fn finish(mut self, stamp: Instant) -> Vec<String> {
        if !self.held.is_empty() {
            let gap = stamp.saturating_duration_since(self.last).as_millis();
            if gap > 0 {
                self.steps.push(format!("wait:{}", gap.min(MAX_WAIT_MS)));
            }
            let held: Vec<u16> = self.held.iter().rev().map(|(c, _)| *c).collect();
            self.steps.extend(held.into_iter().map(|c| Self::event(c, false)));
        }
        self.steps
    }
}

/// What to record.
#[derive(Debug, Clone)]
pub struct Options {
    pub keyboard: bool,
    pub mouse: bool,
    pub capacity: usize,
    pub reserved_keys: Vec<u16>,
}

/// Record until `stop` is set, the game loses focus, or a limit is reached. Returns the steps
/// and the reason recording ended. `verify` guards every batch: a batch read while the game is
/// not in front is discarded and stops recording.
pub fn record(
    options: &Options,
    stop: &Arc<AtomicBool>,
    open_source: impl FnOnce(bool, bool) -> Result<Box<dyn Source>>,
    verify: impl Fn() -> Result<Window>,
    point: impl Fn(&Window) -> Option<(i64, i64)>,
    mut progress: impl FnMut(usize, u64, Option<Hint>),
) -> (Vec<String>, String) {
    let started = Instant::now();
    let mut timeline = Timeline::new(started, options.capacity, options.reserved_keys.iter().copied());
    let mut reason = "Recording stopped.".to_string();
    let mut published = started;
    let mut last_move = started;
    let result: std::result::Result<(), Option<Limit>> = (|| {
        let window = verify().map_err(|_| None)?;
        let mut source = open_source(options.keyboard, options.mouse).map_err(|_| None)?;
        let mut previous = if options.mouse { point(&window) } else { None };
        while !stop.load(Ordering::SeqCst) {
            let events = source.read(Duration::from_millis(40)).map_err(|_| None)?;
            let window = verify().map_err(|_| None)?; // Discard the batch if the game lost focus.
            let now = Instant::now();
            if now.duration_since(started) > TIME_LIMIT {
                reason = "Five-minute recording limit reached.".into();
                break;
            }
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let current = if options.mouse { point(&window) } else { None };
            // The cursor query is the batch endpoint. Interpolate relative motion between
            // snapshots so a fast press/drag/release does not record every button at the end.
            let total = |axis: u16| events.iter().filter(|e| e.kind == 2 && e.code == axis).map(|e| i64::from(e.value)).sum::<i64>();
            let totals = [total(0), total(1)];
            let mut moved = [0i64; 2];
            let event_point = |moved: &[i64; 2]| -> Option<(i64, i64)> {
                let (Some(before), Some(after)) = (previous, current) else { return current };
                let mut coordinates = [0i64; 2];
                for axis in 0..2 {
                    let (b, a) = if axis == 0 { (before.0, after.0) } else { (before.1, after.1) };
                    let value = if totals[axis] != 0 {
                        (b as f64 + (a - b) as f64 * moved[axis] as f64 / totals[axis] as f64).round() as i64
                    } else {
                        a
                    };
                    coordinates[axis] = value.clamp(b.min(a), b.max(a));
                }
                Some((coordinates[0], coordinates[1]))
            };
            let mut motion = false;
            for event in &events {
                let stamp = event.stamp.max(timeline.last).min(now);
                if event.kind == 1 {
                    let at = if is_button(event.code) { event_point(&moved) } else { None };
                    timeline.key(event.code, event.value, stamp, event.device, at).map_err(Some)?;
                } else if event.code == 6 || event.code == 8 {
                    let (x, y) = if event.code == 6 { (event.value, 0) } else { (0, event.value) };
                    timeline.wheel(x, y, event_point(&moved), stamp).map_err(Some)?;
                } else if event.code < 2 {
                    motion = true;
                    moved[event.code as usize] += i64::from(event.value);
                }
            }
            // Record drags at a bounded rate, not idle cursor motion.
            if motion && timeline.holds_button() && now.duration_since(last_move) >= Duration::from_millis(50) {
                timeline.movement(current, now).map_err(Some)?;
                last_move = now;
            }
            previous = current;
            if now.duration_since(published) >= Duration::from_millis(250) {
                let hint = timeline.steps.last().and_then(|s| action_hint(s));
                progress(timeline.steps.len(), now.duration_since(started).as_secs(), hint);
                published = now;
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => {}
        Err(Some(Limit)) => reason = "Action limit reached.".into(),
        // Never put input payloads or account data into status or logs.
        Err(None) => reason = "Recording stopped: game focus changed or input device unavailable.".into(),
    }
    (timeline.finish(Instant::now()), reason)
}

/// The recording position of the pointer in a game window, in reference coordinates.
pub fn reference_point(window: &Window, width: i64, height: i64, cursor: (i32, i32)) -> Option<(i64, i64)> {
    let scale = (window.width as f64 / width as f64).min(window.height as f64 / height as f64);
    if scale <= 0.0 {
        return None;
    }
    let (ox, oy) = crate::detection::map_point(window, width, height, 0, 0);
    let x = crate::detection::round_half_even((cursor.0 - ox) as f64 / scale) as i64;
    let y = crate::detection::round_half_even((cursor.1 - oy) as f64 / scale) as i64;
    ((0..=width).contains(&x) && (0..=height).contains(&y)).then_some((x, y))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn keys_and_waits() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start, 1000, RESERVED_KEYS);
        timeline.key(30, 1, at(start, 100), 0, None).unwrap();
        timeline.key(30, 0, at(start, 150), 0, None).unwrap();
        timeline.key(67, 1, at(start, 200), 0, None).unwrap(); // F9 is reserved.
        assert_eq!(timeline.finish(at(start, 300)), ["wait:100", "down:A", "wait:50", "up:A"]);
    }

    #[test]
    fn buttons_move_and_release_on_stop() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start, 1000, []);
        timeline.key(272, 1, start, 1, Some((10, 20))).unwrap();
        timeline.key(272, 1, start, 1, Some((10, 20))).unwrap(); // Repeat from the same device.
        assert_eq!(timeline.finish(at(start, 5)), ["move:10,20", "button:Left,1", "wait:5", "button:Left,0"]);
    }

    #[test]
    fn capacity_keeps_room_for_releases() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start, 3, []);
        timeline.key(30, 1, start, 0, None).unwrap();
        assert!(timeline.key(31, 1, start, 0, None).is_err());
    }

    #[test]
    fn hints_hide_values() {
        assert_eq!(action_hint("text:secret").unwrap().0, "Text entered");
        assert_eq!(action_hint("down:A").unwrap().0, "Key pressed");
        assert_eq!(action_hint("down:ESC").unwrap(), ("{key} pressed".into(), vec![("key".into(), "Esc".into())]));
        assert!(action_hint("wait:5").is_none());
    }

    #[test]
    fn names_follow_python() {
        assert_eq!(code_names()[&29], "LEFTCTRL");
        assert_eq!(code_names()[&30], "A");
    }
}

#[cfg(test)]
mod loop_tests {
    use super::*;

    struct Fake(Vec<Vec<(u8, u16, i32)>>);

    impl Source for Fake {
        fn read(&mut self, _timeout: Duration) -> Result<Vec<RawEvent>> {
            if self.0.is_empty() {
                return Err(crate::Error::msg("closed"));
            }
            let stamp = Instant::now();
            Ok(self.0.remove(0).into_iter().map(|(kind, code, value)| RawEvent { stamp, device: 0, kind, code, value }).collect())
        }
    }

    #[test]
    fn records_until_the_source_ends_and_releases_held_keys() {
        let options = Options { keyboard: true, mouse: true, capacity: CAPACITY, reserved_keys: vec![] };
        let stop = Arc::new(AtomicBool::new(false));
        let batches = vec![vec![(1, 30, 1)], vec![(1, 272, 1), (1, 272, 0)], vec![(2, 8, -1)]];
        let (steps, reason) = record(
            &options,
            &stop,
            |_, _| Ok(Box::new(Fake(batches)) as Box<dyn Source>),
            || Ok(Window::default()),
            |_| Some((5, 6)),
            |_, _, _| {},
        );
        let actions: Vec<&String> = steps.iter().filter(|s| !s.starts_with("wait:")).collect();
        assert_eq!(actions, ["down:A", "move:5,6", "button:Left,1", "button:Left,0", "wheel:0,-1", "up:A"]);
        assert_eq!(reason, "Recording stopped: game focus changed or input device unavailable.");
    }

    #[test]
    fn stop_flag_ends_cleanly() {
        let options = Options { keyboard: true, mouse: false, capacity: CAPACITY, reserved_keys: vec![] };
        let stop = Arc::new(AtomicBool::new(true));
        let (steps, reason) =
            record(&options, &stop, |_, _| Ok(Box::new(Fake(vec![])) as Box<dyn Source>), || Ok(Window::default()), |_| None, |_, _, _| {});
        assert!(steps.is_empty());
        assert_eq!(reason, "Recording stopped.");
    }
}
