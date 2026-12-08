//! Anti-AFK: GeForce NOW ends a session after about 8 minutes without input. Nudge the pointer
//! every 5 minutes; a skipped nudge retries every 15 seconds inside the remaining margin.
//!
//! The steps that the Python app scheduled with GLib timeouts are a small state machine here,
//! advanced by the controller's tick.

use std::time::{Duration, Instant};

use gfn_core::detection::Window;
use gfn_windows::window::{active_window, all_windows, as_window, bring_to_front, foreground, hwnd_of, input_idle_ms, is_minimized, restore};
use gfn_windows::{desktops, input};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, SetCursorPos, ShowWindow};

pub const INTERVAL: Duration = Duration::from_secs(300);
pub const RETRY: Duration = Duration::from_secs(15);
/// Input this recent while GFN is focused means the user is playing.
const PLAYING_MS: u32 = 1000;
/// Never switch focus while the user is typing or clicking elsewhere.
const QUIET_MS: u32 = 1500;
/// GFN's stream needs a moment after focus before it takes input.
const SETTLE: Duration = Duration::from_millis(250);
const DESKTOP_WAIT: Duration = Duration::from_secs(2);
const NUDGE_HOLD: Duration = Duration::from_millis(150);

/// Where anti-AFK may act when GFN is not in front ("always", "same_desktop", "focused").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub background: bool,
    pub desktop: bool,
}

impl Scope {
    pub fn from_setting(value: &str) -> Self {
        Scope { background: value != "focused", desktop: value == "always" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Hand focus back to `previous` after the nudge.
    Restore,
    /// Switch back to the user's desktop after the nudge.
    ComeBack { steps: i32, home: [u8; 16], away: [u8; 16], previous: usize },
}

#[derive(Debug, Clone, Copy)]
enum Task {
    /// Undo an in-place nudge if the same window is still in front.
    InPlace { at: Instant, hwnd: usize },
    /// Waiting for the stream to settle after bringing GFN forward.
    Act { at: Instant, hwnd: usize, previous: usize, home: (i32, i32), minimized: bool, switch: bool, next: Next },
    /// Undo the nudge and put focus, pointer and minimized state back.
    Finish { at: Instant, hwnd: usize, previous: usize, home: (i32, i32), minimized: bool, switch: bool, center: Option<(i32, i32)>, nudged: bool, next: Next },
    /// Waiting for a desktop switch to GFN's desktop.
    Arrive { deadline: Instant, hwnd: usize, steps: i32, home: [u8; 16], away: [u8; 16], previous: usize },
    /// Waiting for the switch back to the user's desktop.
    Settle { deadline: Instant, home: [u8; 16], previous: usize },
}

#[derive(Debug, Default)]
pub struct Afk {
    due: Option<Instant>,
    started: Option<Instant>,
    task: Option<Task>,
}

fn handle(hwnd: usize) -> HWND {
    hwnd as HWND
}

fn inside(window: &Window, x: i32, y: i32) -> bool {
    window.x + 20 < x && x < window.x + window.width - 20 && window.y + 20 < y && y < window.y + window.height - 20
}

fn address_hwnd(window: &Window) -> usize {
    hwnd_of(&window.address).map(|h| h as usize).unwrap_or(0)
}

/// GFN windows on the desktop being shown.
pub fn nearby(games: &[Window]) -> Vec<Window> {
    games.iter().filter(|g| desktops::on_current(handle(address_hwnd(g)))).cloned().collect()
}

impl Afk {
    pub fn active(&self) -> bool {
        self.due.is_some()
    }

    pub fn toggle(&mut self) -> bool {
        if self.due.is_some() {
            self.due = None;
            self.started = None;
        } else {
            let now = Instant::now();
            self.due = Some(now);
            self.started = Some(now);
        }
        self.active()
    }

    pub fn started(&self) -> Option<Instant> {
        self.started
    }

    pub fn next_in(&self, now: Instant) -> Duration {
        self.due.map(|due| due.saturating_duration_since(now)).unwrap_or_default()
    }

    /// True while focus or the desktop is switched for a nudge.
    pub fn switching(&self) -> bool {
        matches!(self.task, Some(Task::Act { .. } | Task::Finish { .. } | Task::Arrive { .. } | Task::Settle { .. }))
    }

    fn retry(&mut self) {
        if self.due.is_some() {
            self.due = Some(Instant::now() + RETRY);
        }
    }

    /// Advance; `blocked` is true while a macro plays or records.
    pub fn tick(&mut self, now: Instant, scope: Scope, blocked: bool) {
        if let Some(task) = self.task {
            self.step(task, now, blocked);
            return;
        }
        let Some(due) = self.due else { return };
        let window = active_window();
        let focused = window.is_gfn_session();
        let idle = input_idle_ms();
        if focused && idle < PLAYING_MS {
            // The user (or a macro) is already giving GFN input.
            self.due = Some(due.max(now + INTERVAL));
            return;
        }
        if now < due {
            return;
        }
        if blocked {
            self.due = Some(now + RETRY);
            return;
        }
        let target = if focused {
            if let Ok((x, y)) = input::cursor_position()
                && inside(&window, x, y) {
                    self.due = Some(now + INTERVAL);
                    // Relative motion reaches GFN as real mouse input, also while a game
                    // captures and recenters the pointer. Undo it the same way.
                    let _ = input::nudge_mouse(8, 0);
                    self.task = Some(Task::InPlace { at: now + NUDGE_HOLD, hwnd: address_hwnd(&window) });
                    return;
                }
            window.clone()
        } else {
            // A minimized GFN session is still alive; only stop once GFN is gone.
            let games = all_windows(true);
            if games.is_empty() {
                self.due = None;
                self.started = None;
                return;
            }
            if !scope.background {
                self.due = Some(now + RETRY); // Nudges soon after the user returns to GFN.
                return;
            }
            let here = nearby(&games);
            if here.is_empty() && !scope.desktop {
                self.due = Some(now + RETRY);
                return;
            }
            here.into_iter().next().unwrap_or_else(|| games[0].clone())
        };
        if idle < QUIET_MS {
            self.due = Some(now + RETRY);
            return;
        }
        self.due = Some(now + INTERVAL);
        let hwnd = address_hwnd(&target);
        if !focused && !desktops::on_current(handle(hwnd)) {
            self.desktop_nudge(hwnd, now);
        } else {
            self.brief_nudge(hwnd, !focused, true, Next::Restore, now);
        }
    }

    /// Bring GFN forward for a moment and nudge the pointer inside it.
    fn brief_nudge(&mut self, hwnd: usize, switch: bool, restore_focus: bool, next: Next, now: Instant) {
        let previous = if restore_focus { foreground() as usize } else { 0 };
        let Ok(home) = input::cursor_position() else {
            self.retry();
            self.finish_next(next);
            return;
        };
        let minimized = switch && is_minimized(handle(hwnd));
        if minimized {
            restore(handle(hwnd));
        }
        if switch && !bring_to_front(handle(hwnd)) {
            if minimized {
                unsafe { ShowWindow(handle(hwnd), SW_SHOWMINNOACTIVE) };
            }
            self.retry();
            self.finish_next(next);
            return;
        }
        let at = if switch { now + SETTLE } else { now };
        self.task = Some(Task::Act { at, hwnd, previous, home, minimized, switch, next });
    }

    fn desktop_nudge(&mut self, hwnd: usize, now: Instant) {
        let (Some(home), Some(away)) = (desktops::current_desktop(), desktops::desktop_of(handle(hwnd))) else {
            self.retry();
            return;
        };
        let Some(steps) = desktops::distance_to(Some(away)).filter(|s| *s != 0) else {
            self.retry();
            return;
        };
        let previous = foreground() as usize;
        if desktops::switch_by(steps).is_err() {
            self.retry();
            return;
        }
        self.task = Some(Task::Arrive { deadline: now + DESKTOP_WAIT, hwnd, steps, home, away, previous });
    }

    fn finish_next(&mut self, next: Next) {
        self.task = None;
        if let Next::ComeBack { steps, home, away, previous } = next {
            self.come_back(steps, home, away, previous);
        }
    }

    fn come_back(&mut self, steps: i32, home: [u8; 16], away: [u8; 16], previous: usize) {
        // Only undo our own switch: if the user went to another desktop, stay there.
        if desktops::current_desktop() == Some(away) && desktops::switch_by(-steps).is_err() {
            self.task = None;
            return;
        }
        self.task = Some(Task::Settle { deadline: Instant::now() + DESKTOP_WAIT, home, previous });
    }

    fn step(&mut self, task: Task, now: Instant, blocked: bool) {
        match task {
            Task::InPlace { at, hwnd } => {
                if now < at {
                    return;
                }
                if foreground() as usize == hwnd && !blocked {
                    let _ = input::nudge_mouse(-8, 0);
                }
                self.task = None;
            }
            Task::Act { at, hwnd, previous, home, minimized, switch, next } => {
                if now < at {
                    return;
                }
                let finish = Task::Finish { at: now, hwnd, previous, home, minimized, switch, center: None, nudged: false, next };
                if foreground() as usize != hwnd || blocked {
                    self.task = Some(finish);
                    return;
                }
                let game = as_window(handle(hwnd));
                let center = (game.x + game.width / 2, game.y + game.height / 2);
                unsafe { SetCursorPos(center.0, center.1) };
                let nudged = input::nudge_mouse(8, 0).is_ok();
                self.task = Some(Task::Finish { at: now + NUDGE_HOLD, hwnd, previous, home, minimized, switch, center: Some(center), nudged, next });
            }
            Task::Finish { at, hwnd, previous, home, minimized, switch, center, nudged, next } => {
                if now < at {
                    return;
                }
                if nudged && foreground() as usize == hwnd {
                    let _ = input::nudge_mouse(-8, 0);
                }
                if center.is_some() && input::cursor_position().ok() == center {
                    unsafe { SetCursorPos(home.0, home.1) };
                }
                // Hand focus back only if the user has not moved on meanwhile.
                let ours = switch && foreground() as usize == hwnd;
                if minimized && !is_minimized(handle(hwnd)) {
                    unsafe { ShowWindow(handle(hwnd), SW_SHOWMINNOACTIVE) };
                }
                if ours && previous != 0 {
                    bring_to_front(handle(previous));
                }
                self.finish_next(next);
            }
            Task::Arrive { deadline, hwnd, steps, home, away, previous } => {
                if desktops::on_current(handle(hwnd)) {
                    self.task = None;
                    self.brief_nudge(hwnd, true, false, Next::ComeBack { steps, home, away, previous }, now);
                } else if now >= deadline {
                    self.retry();
                    self.come_back(steps, home, away, previous);
                }
            }
            Task::Settle { deadline, home, previous } => {
                if desktops::current_desktop() != Some(home) && now < deadline {
                    return;
                }
                if previous != 0 && desktops::current_desktop() == Some(home) && foreground() as usize != previous {
                    bring_to_front(handle(previous));
                }
                self.task = None;
            }
        }
    }

    /// What the HUD shows: (game window to place it by, mode).
    pub fn view(&self, scope: Scope) -> Option<(Window, &'static str)> {
        self.due?;
        let window = active_window();
        if window.is_gfn_session() {
            return Some((window, "focused"));
        }
        let games = all_windows(true);
        let here = nearby(&games);
        let game = here.first().or(games.first()).cloned().unwrap_or(window);
        let mode = if !scope.background {
            "paused"
        } else if !here.is_empty() || games.is_empty() {
            "background"
        } else if scope.desktop {
            "desktop"
        } else {
            "elsewhere"
        };
        Some((game, mode))
    }
}
