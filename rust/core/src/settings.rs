//! App preferences (settings.json), separate from macros and credentials.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::discord;
use crate::library::atomic_write;
use crate::remap;
use crate::{Error, Result};

/// Actions with an app-wide shortcut, in display order, with their defaults.
pub const SHORTCUT_ACTIONS: [(&str, &str); 4] = [("picker", "F9"), ("vpn", "F10"), ("afk", ""), ("hotspot", "F12")];
/// Open / stop macros also starts and stops recording, so it always keeps a key.
pub const REQUIRED_SHORTCUTS: [&str; 1] = ["picker"];
/// Watched by the keyboard hook rather than RegisterHotKey, so they may use F12.
pub const HOOK_SHORTCUTS: [&str; 2] = ["hotspot", "macro"];
pub const MODIFIERS: [(&str, u32); 3] = [("Ctrl", 2), ("Alt", 1), ("Shift", 4)];
pub const SIZES: [(&str, (i32, i32, i32)); 3] =
    [("compact", (360, 480, 520)), ("standard", (430, 520, 600)), ("large", (600, 600, 680))];
pub const AFK_SCOPES: [(&str, &str); 3] =
    [("always", "Always, even behind other windows"), ("same_desktop", "Only on the desktop you are using"), ("focused", "Only while GFN is in front")];
pub const F9_SCOPES: [(&str, &str); 4] = [
    ("always", "Always"),
    ("running", "When GeForce NOW is running"),
    ("focused", "When GeForce NOW is focused"),
    ("game", "When a GFN game is running"),
];
/// background_input is the Rust build's own (Python leaves it out of settings.json on saving).
const BOOLEAN_KEYS: [&str; 10] = [
    "cloud_secrets", "cloud_encrypt", "discord", "discord_popup_name", "animations", "first_f9", "reopen_after_macro", "afk_background", "afk_compact", "background_input",
];

/// A shortcut as (modifier mask, virtual key): Alt=1, Ctrl=2, Shift=4; F1 = 0x70.
pub type Chord = (u32, u32);

/// The side buttons of a mouse, by their virtual keys: Mouse4 goes back, Mouse5 forward. The
/// other buttons and the wheel stay with the game.
pub const MOUSE_BUTTONS: [(&str, u32); 2] = [("Mouse4", 5), ("Mouse5", 6)];

pub fn is_mouse_chord(chord: Chord) -> bool {
    MOUSE_BUTTONS.iter().any(|(_, key)| *key == chord.1)
}

pub fn shortcut_valid_syntax(label: &str) -> bool {
    let mut rest = label;
    for prefix in ["Ctrl+", "Alt+", "Shift+"] {
        if let Some(stripped) = rest.strip_prefix(prefix) {
            rest = stripped;
        }
    }
    if MOUSE_BUTTONS.iter().any(|(name, _)| *name == rest) {
        return true;
    }
    match rest.strip_prefix('F') {
        Some(number) => {
            !number.starts_with('0') && number.parse::<u32>().is_ok_and(|n| (1..=12).contains(&n))
                && number.chars().all(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

pub fn shortcut_chord(label: &str) -> Option<Chord> {
    if !shortcut_valid_syntax(label) {
        return None;
    }
    let parts: Vec<&str> = label.split('+').collect();
    let (last, mods) = parts.split_last()?;
    let mask = MODIFIERS.iter().filter(|(name, _)| mods.contains(name)).map(|(_, m)| m).sum();
    let key = match MOUSE_BUTTONS.iter().find(|(name, _)| name == last) {
        Some((_, key)) => *key,
        None => 0x6f + last[1..].parse::<u32>().ok()?,
    };
    Some((mask, key))
}

/// The label of a pressed chord; None when it cannot be a shortcut (another key, or Windows held).
pub fn shortcut_label(chord: Chord) -> Option<String> {
    let (mask, key) = chord;
    let name = match MOUSE_BUTTONS.iter().find(|(_, k)| *k == key) {
        Some((name, _)) => name.to_string(),
        None if (0x70..=0x7b).contains(&key) => format!("F{}", key - 0x6f),
        None => return None,
    };
    if mask > 7 {
        return None;
    }
    let mut parts: Vec<String> =
        MODIFIERS.iter().filter(|(_, m)| mask & m != 0).map(|(name, _)| name.to_string()).collect();
    parts.push(name);
    Some(parts.join("+"))
}

/// Why `label` cannot be the shortcut for `action`; None when it can.
pub fn shortcut_error(action: &str, label: &str) -> Option<&'static str> {
    if label.is_empty() && !REQUIRED_SHORTCUTS.contains(&action) {
        return None;
    }
    if !shortcut_valid_syntax(label) {
        return Some("Choose F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift.");
    }
    if !HOOK_SHORTCUTS.contains(&action) && label.rsplit('+').next() == Some("F12") {
        return Some("Windows reserves F12. It can only be used for the hotspot shortcut and macros.");
    }
    if label == "Alt+F4" {
        return Some("Alt+F4 is reserved for closing windows.");
    }
    None
}

pub fn shortcut_duplicates(shortcuts: &BTreeMap<String, String>) -> bool {
    let assigned: Vec<&String> = shortcuts.values().filter(|l| !l.is_empty()).collect();
    let mut unique = assigned.clone();
    unique.sort();
    unique.dedup();
    unique.len() != assigned.len()
}

pub fn default_shortcuts() -> BTreeMap<String, String> {
    SHORTCUT_ACTIONS.iter().map(|(a, l)| (a.to_string(), l.to_string())).collect()
}

/// settings.json. Unknown keys from newer versions are kept when saving.
#[derive(Debug, Clone)]
pub struct Settings {
    pub path: PathBuf,
    data: Map<String, Value>,
}

fn defaults() -> Map<String, Value> {
    let Value::Object(map) = json!({
        "language": "en", "animations": true, "size": "standard", "f9_scope": "always",
        "first_f9": true, "reopen_after_macro": true, "afk_background": true, "afk_scope": "always",
        "afk_compact": false, "background_input": false, "discord": false, "discord_app": "game",
        "discord_app_id": "", "discord_popup_name": false, "discord_games": {}, "discord_recent": [], "shortcuts": default_shortcuts(),
        "cloud_secrets": true, "cloud_encrypt": false, "remaps": [],
    }) else {
        unreachable!()
    };
    map
}

fn one_of<T>(table: &[(&str, T)], value: &Value) -> bool {
    value.as_str().is_some_and(|v| table.iter().any(|(k, _)| *k == v))
}

pub fn valid(key: &str, value: &Value) -> bool {
    match key {
        "language" => matches!(value.as_str(), Some("en" | "ko")),
        k if BOOLEAN_KEYS.contains(&k) => value.is_boolean(),
        "f9_scope" => one_of(&F9_SCOPES, value),
        "afk_scope" => one_of(&AFK_SCOPES, value),
        "size" => one_of(&SIZES, value),
        "discord_app" => one_of(&discord::APPS, value),
        "discord_app_id" => value.as_str().is_some_and(|id| id.is_empty() || discord::is_id(id)),
        "discord_games" => discord::valid_saved(value),
        "discord_recent" => discord::valid_recent(value),
        "remaps" => remap::valid_saved(value),
        "shortcuts" => {
            let Some(map) = value.as_object() else { return false };
            let expected: Vec<&str> = SHORTCUT_ACTIONS.iter().map(|(a, _)| *a).collect();
            if map.len() != expected.len() || !expected.iter().all(|a| map.contains_key(*a)) {
                return false;
            }
            let mut labels = BTreeMap::new();
            for (action, label) in map {
                let Some(label) = label.as_str() else { return false };
                if shortcut_error(action, label).is_some() {
                    return false;
                }
                labels.insert(action.clone(), label.to_string());
            }
            !shortcut_duplicates(&labels)
        }
        _ => false,
    }
}

impl Settings {
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut data = defaults();
        if let Some(Value::Object(stored)) =
            std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok())
        {
            for (key, value) in &stored {
                let mut value = value.clone();
                if key == "first_f9"
                    && let Some(old @ ("login" | "full" | "picker")) = value.as_str() {
                        value = Value::Bool(old != "picker");
                    }
                if key == "shortcuts"
                    && let Value::Object(stored_keys) = &value {
                        // Actions added later start with their default instead of resetting all keys.
                        let filled: Map<String, Value> = SHORTCUT_ACTIONS
                            .iter()
                            .map(|(action, default)| {
                                (action.to_string(), stored_keys.get(*action).cloned().unwrap_or(json!(default)))
                            })
                            .collect();
                        value = Value::Object(filled);
                    }
                if valid(key, &value) {
                    data.insert(key.clone(), value);
                } else if !defaults().contains_key(key) {
                    data.insert(key.clone(), value); // Keep settings this version does not know.
                }
            }
            if !stored.contains_key("afk_scope") && stored.get("afk_background") == Some(&Value::Bool(false)) {
                data.insert("afk_scope".into(), json!("focused")); // The old switch's Off.
            }
        }
        Settings { path, data }
    }

    pub fn get(&self, key: &str) -> &Value {
        self.data.get(key).unwrap_or(&Value::Null)
    }

    pub fn str(&self, key: &str) -> &str {
        self.get(key).as_str().unwrap_or("")
    }

    pub fn bool(&self, key: &str) -> bool {
        self.get(key).as_bool().unwrap_or(false)
    }

    pub fn language(&self) -> &str {
        self.str("language")
    }

    pub fn shortcuts(&self) -> BTreeMap<String, String> {
        self.get("shortcuts")
            .as_object()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
            .unwrap_or_else(default_shortcuts)
    }

    pub fn shortcut(&self, action: &str) -> String {
        self.shortcuts().get(action).cloned().unwrap_or_default()
    }

    pub fn size(&self) -> (i32, i32, i32) {
        SIZES.iter().find(|(k, _)| *k == self.str("size")).map(|(_, s)| *s).unwrap_or(SIZES[1].1)
    }

    pub fn set(&mut self, key: &str, value: Value) -> Result<()> {
        if !valid(key, &value) {
            return Err(Error::msg("Invalid preference"));
        }
        let mut updated = self.data.clone();
        updated.insert(key.to_string(), value);
        atomic_write(&self.path, &Value::Object(updated.clone()))?;
        self.data = updated;
        Ok(())
    }

    pub fn set_shortcuts(&mut self, shortcuts: &BTreeMap<String, String>) -> Result<()> {
        let map: Map<String, Value> = SHORTCUT_ACTIONS
            .iter()
            .map(|(a, _)| (a.to_string(), json!(shortcuts.get(*a).cloned().unwrap_or_default())))
            .collect();
        self.set("shortcuts", Value::Object(map))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_rules() {
        assert_eq!(shortcut_error("picker", ""), Some("Choose F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift."));
        assert_eq!(shortcut_error("vpn", ""), None);
        assert!(shortcut_error("vpn", "F12").is_some());
        assert_eq!(shortcut_error("hotspot", "F12"), None);
        assert_eq!(shortcut_error("macro", "Ctrl+Shift+F12"), None);
        assert!(shortcut_error("vpn", "Shift+Ctrl+F1").is_some());
        assert!(shortcut_error("vpn", "F13").is_some());
        assert!(shortcut_error("vpn", "F01").is_some());
        assert!(shortcut_error("vpn", "Alt+F4").is_some());
        assert_eq!(shortcut_chord("Ctrl+Alt+F2"), Some((3, 0x71)));
        assert_eq!(shortcut_label((7, 0x7b)).as_deref(), Some("Ctrl+Alt+Shift+F12"));
        assert_eq!(shortcut_label((3, 0x20)), None);
        assert_eq!(shortcut_label((8, 0x70)), None);
    }

    #[test]
    fn side_buttons_are_shortcuts() {
        for action in ["picker", "vpn", "afk", "hotspot", "macro"] {
            assert_eq!(shortcut_error(action, "Mouse4"), None);
            assert_eq!(shortcut_error(action, "Ctrl+Shift+Mouse5"), None);
        }
        for label in ["Mouse1", "Mouse2", "Mouse3", "Mouse6", "mouse4", "Mouse"] {
            assert!(shortcut_error("macro", label).is_some(), "{label}");
        }
        for label in ["Mouse4", "Mouse5", "Ctrl+Alt+Mouse5"] {
            let chord = shortcut_chord(label).unwrap();
            assert!(is_mouse_chord(chord));
            assert_eq!(shortcut_label(chord).as_deref(), Some(label));
        }
        assert!(!is_mouse_chord((0, 0x78)));
        assert!(valid("shortcuts", &json!({"picker": "Mouse4", "vpn": "Ctrl+Mouse4", "afk": "Mouse5", "hotspot": ""})));
        assert!(!valid("shortcuts", &json!({"picker": "Mouse4", "vpn": "Mouse4", "afk": "", "hotspot": ""})));
    }

    #[test]
    fn load_fills_new_shortcuts_and_migrates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"language":"ko","first_f9":"picker","afk_background":false,
            "shortcuts":{"picker":"F9","vpn":"F10","hotspot":"F12"},"future":1}"#).unwrap();
        let mut settings = Settings::load(&path);
        assert_eq!(settings.language(), "ko");
        assert!(!settings.bool("first_f9"));
        assert_eq!(settings.str("afk_scope"), "focused");
        assert_eq!(settings.shortcut("afk"), "");
        settings.set("size", json!("large")).unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["future"], json!(1));
        assert_eq!(saved["size"], json!("large"));
        assert!(settings.set("size", json!("huge")).is_err());
    }

    #[test]
    fn duplicates_are_invalid() {
        let value = json!({"picker": "F9", "vpn": "F9", "afk": "", "hotspot": ""});
        assert!(!valid("shortcuts", &value));
        let value = json!({"picker": "F9", "vpn": "", "afk": "", "hotspot": ""});
        assert!(valid("shortcuts", &value));
    }
}
