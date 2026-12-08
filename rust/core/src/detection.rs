//! Which windows are GeForce NOW game sessions, and which game each one is.

use std::collections::{BTreeMap, BTreeSet};

use crate::pattern::{self, fixed, remove};
use crate::profiles::{Profile, detect_profile};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Window {
    /// "<hwnd hex>.<pid>" on Windows; stable for the window's lifetime.
    pub address: String,
    pub title: String,
    /// "geforcenow" for the trusted GFN executables, empty for other apps.
    pub window_class: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub const GFN_IDLE_TITLE: &str = "GeForce NOW";
const NATIVE_CLASSES: [&str; 3] = ["geforcenow", "geforce now", "gfn"];

pub fn gfn_app_class(class: &str) -> bool {
    fixed(r"(?i)(geforce|gfn|nvidia|electron|chrome|chromium|firefox)").is_match(class).unwrap_or(false)
}

pub fn native_class(class: &str) -> bool {
    NATIVE_CLASSES.contains(&class.to_lowercase().as_str())
}

/// The real game title, independent of display aliases.
pub fn game_title(title: &str) -> String {
    let name = remove(r"(?i)^geforce\s*now\b\s*", title.trim());
    let name = remove(r"^[-–—:]\s*", &name);
    let name = remove(
        r"(?i)\s+[-–—]\s+(?:GeForce\s*NOW|Chromium|Google Chrome|Mozilla Firefox)$",
        &name,
    );
    let name = name.trim().to_string();
    if ["", "chromium", "google chrome", "mozilla firefox"].contains(&name.to_lowercase().as_str()) {
        return String::new();
    }
    name
}

fn legacy_name(name: &str) -> Option<&'static str> {
    match name.to_lowercase().as_str() {
        "스타레일" => Some("Honkai: Star Rail"),
        "젠존제" => Some("Zenless Zone Zero"),
        "명조" => Some("Wuthering Waves"),
        "이환" => Some("Neverness to Everness"),
        "super raft boat classic" => Some("Salsa Now"),
        _ => None,
    }
}

/// The display name of a game title.
pub fn game_name(title: &str) -> String {
    let name = game_title(title);
    legacy_name(&name).map(String::from).unwrap_or(name)
}

impl Window {
    pub fn is_gfn_window(&self) -> bool {
        if self.address.is_empty() {
            return false;
        }
        if native_class(&self.window_class) {
            return true;
        }
        gfn_app_class(&self.window_class)
            && fixed(r"(?i)^geforce\s*now\b|[-–—]\s*geforce\s*now$").is_match(self.title.trim()).unwrap_or(false)
    }

    pub fn is_gfn_idle(&self) -> bool {
        gfn_app_class(&self.window_class) && self.title.trim() == GFN_IDLE_TITLE
    }

    /// A GFN window whose title changed from the idle title to a game.
    pub fn is_gfn_session(&self) -> bool {
        let title = self.title.trim();
        gfn_app_class(&self.window_class) && !title.is_empty() && title != GFN_IDLE_TITLE
    }
}

/// Map a point at the profile's reference resolution into the window, letterboxed.
pub fn map_point(window: &Window, ref_width: i64, ref_height: i64, x: i64, y: i64) -> (i32, i32) {
    let scale = (window.width as f64 / ref_width as f64).min(window.height as f64 / ref_height as f64);
    let content_width = ref_width as f64 * scale;
    let content_height = ref_height as f64 * scale;
    let offset_x = window.x as f64 + (window.width as f64 - content_width) / 2.0;
    let offset_y = window.y as f64 + (window.height as f64 - content_height) / 2.0;
    (round_half_even(offset_x + x as f64 * scale), round_half_even(offset_y + y as f64 * scale))
}

/// Python's round(): halves go to the even neighbour.
pub fn round_half_even(value: f64) -> i32 {
    let floor = value.floor();
    let diff = value - floor;
    let result = if diff > 0.5 || (diff == 0.5 && floor % 2.0 != 0.0) { floor + 1.0 } else { floor };
    result as i32
}

/// The inverse of [`map_point`], for capturing a click position.
pub fn unmap_point(window: &Window, ref_width: i64, ref_height: i64, x: i32, y: i32) -> Option<(i64, i64)> {
    let scale = (window.width as f64 / ref_width as f64).min(window.height as f64 / ref_height as f64);
    if scale <= 0.0 {
        return None;
    }
    let offset_x = window.x as f64 + (window.width as f64 - ref_width as f64 * scale) / 2.0;
    let offset_y = window.y as f64 + (window.height as f64 - ref_height as f64 * scale) / 2.0;
    let source_x = ((x as f64 - offset_x) / scale).round() as i64;
    let source_y = ((y as f64 - offset_y) / scale).round() as i64;
    ((0..=ref_width).contains(&source_x) && (0..=ref_height).contains(&source_y)).then_some((source_x, source_y))
}

pub type Game = (Window, Option<Profile>);

/// GFN windows showing a game, keyed by address.
pub fn candidates(windows: &[Window], profiles: &[Profile]) -> BTreeMap<String, Game> {
    let mut result = BTreeMap::new();
    for window in windows {
        if !gfn_app_class(&window.window_class) {
            continue;
        }
        let profile = detect_profile(profiles, &window.title).cloned();
        // Unknown titles only qualify in the actual GFN app, which avoids mail and other pages.
        let native = native_class(&window.window_class);
        if !game_name(&window.title).is_empty() && (profile.is_some() || (native && window.is_gfn_session())) {
            result.insert(window.address.clone(), (window.clone(), profile));
        }
    }
    result
}

pub fn session_key(window: &Window, profile: Option<&Profile>) -> String {
    match profile {
        Some(profile) => format!("{}:rule:{}", window.address, profile.title_re),
        None => format!("{}:{}", window.address, window.title),
    }
}

/// Live game sessions and which of them already had their first-F9 login.
#[derive(Debug, Default, Clone)]
pub struct Sessions {
    pub games: BTreeMap<String, Game>,
    pub attempted: BTreeSet<String>,
    pub last_address: Option<String>,
}

impl Sessions {
    pub fn new(attempted: impl IntoIterator<Item = String>) -> Self {
        Sessions { attempted: attempted.into_iter().collect(), ..Default::default() }
    }

    pub fn update(&mut self, windows: &[Window], profiles: &[Profile], blocked: Option<&dyn Fn(&Game) -> bool>) {
        let observed = candidates(windows, profiles);
        for (window, profile) in observed.values() {
            // Older releases keyed claims by display name; keep those claims.
            if let Some(profile) = profile {
                let prefix = format!("{}:", window.address);
                let wanted = game_name(&profile.name);
                let legacy = self.attempted.iter().any(|claim| {
                    claim.strip_prefix(&prefix).is_some_and(|rest| game_name(rest) == wanted)
                });
                if legacy {
                    self.attempted.insert(session_key(window, Some(profile)));
                }
            }
        }
        let live: BTreeSet<String> = observed.values().map(|(w, p)| session_key(w, p.as_ref())).collect();
        self.attempted.retain(|claim| live.contains(claim));
        self.games = observed.into_iter().filter(|(_, game)| blocked.is_none_or(|b| !b(game))).collect();
    }

    pub fn select(&mut self, active: &Window) -> Option<Game> {
        if let Some(game) = self.games.get(&active.address) {
            self.last_address = Some(active.address.clone());
            return Some(game.clone());
        }
        if let Some(game) = self.last_address.as_ref().and_then(|a| self.games.get(a)) {
            return Some(game.clone());
        }
        if self.games.len() == 1 {
            return self.games.values().next().cloned();
        }
        None
    }

    pub fn claim_first(&mut self, game: Option<&Game>) -> bool {
        let Some((window, Some(profile))) = game else { return false };
        self.attempted.insert(session_key(window, Some(profile)))
    }
}

/// True when `title` belongs to the GFN app's own idle/branded pages rather than a game.
pub fn branded_title(title: &str) -> bool {
    let title = title.trim();
    fixed(r"(?i)^geforce\s*now\b").is_match(title).unwrap_or(false)
        || fixed(r"(?i)[-–—]\s*geforce\s*now$").is_match(title).unwrap_or(false)
}

pub fn pattern_matches(pattern_text: &str, title: &str) -> bool {
    pattern::search(pattern_text, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(title: &str, class: &str) -> Window {
        Window { address: "1.2".into(), title: title.into(), window_class: class.into(), x: 0, y: 0, width: 1920, height: 1080 }
    }

    #[test]
    fn titles_and_names() {
        assert_eq!(game_title("GeForce NOW - Honkai: Star Rail"), "Honkai: Star Rail");
        assert_eq!(game_title("Wuthering Waves - GeForce NOW"), "Wuthering Waves");
        assert_eq!(game_title("GeForce NOW"), "");
        assert_eq!(game_title("Google Chrome"), "");
        assert_eq!(game_name("명조"), "Wuthering Waves");
        assert_eq!(game_name("Super Raft Boat Classic"), "Salsa Now");
    }

    #[test]
    fn sessions_and_idle() {
        assert!(window("Honkai: Star Rail", "geforcenow").is_gfn_session());
        assert!(window("GeForce NOW", "geforcenow").is_gfn_idle());
        assert!(!window("GeForce NOW", "geforcenow").is_gfn_session());
        assert!(!window("Mail", "").is_gfn_session());
    }

    #[test]
    fn map_point_letterboxes() {
        let w = Window { x: 100, y: 0, width: 2560, height: 1080, ..window("", "") };
        assert_eq!(map_point(&w, 1920, 1080, 0, 0), (420, 0));
        assert_eq!(map_point(&w, 1920, 1080, 1920, 1080), (2340, 1080));
        assert_eq!(unmap_point(&w, 1920, 1080, 420, 0), Some((0, 0)));
    }

    #[test]
    fn round_like_python() {
        assert_eq!(round_half_even(0.5), 0);
        assert_eq!(round_half_even(1.5), 2);
        assert_eq!(round_half_even(2.5), 2);
        assert_eq!(round_half_even(2.6), 3);
    }

    #[test]
    fn first_login_is_claimed_once() {
        let profile = Profile::detection("Star Rail", "(?i)star\\s*rail", 1920, 1080);
        let mut sessions = Sessions::default();
        sessions.update(&[window("Honkai: Star Rail", "geforcenow")], std::slice::from_ref(&profile), None);
        let game = sessions.select(&window("Honkai: Star Rail", "geforcenow"));
        assert!(game.is_some());
        assert!(sessions.claim_first(game.as_ref()));
        assert!(!sessions.claim_first(game.as_ref()));
        sessions.update(&[], &[profile], None);
        assert!(sessions.attempted.is_empty());
    }
}
