//! Key names to Linux evdev codes, the key format macros are stored in on every platform.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::{Error, Result};

const HEADER: &str = include_str!("../../../assets/input-event-codes.h");

pub const LEFTCTRL: u16 = 29;
pub const LEFTSHIFT: u16 = 42;
pub const LEFTALT: u16 = 56;
pub const TAB: u16 = 15;
pub const ENTER: u16 = 28;
pub const ESC: u16 = 1;
pub const BACKSPACE: u16 = 14;
pub const A: u16 = 30;

/// `#define KEY_NAME value` from input-event-codes.h; a later definition wins, as in Python.
pub fn definitions() -> &'static HashMap<String, u16> {
    static DEFINITIONS: OnceLock<HashMap<String, u16>> = OnceLock::new();
    DEFINITIONS.get_or_init(|| {
        let mut map = HashMap::new();
        for line in HEADER.lines() {
            let Some(rest) = line.strip_prefix("#define") else { continue };
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let mut parts = rest.split_whitespace();
            let (Some(name), Some(value)) = (parts.next(), parts.next()) else { continue };
            let Some(key) = name.strip_prefix("KEY_") else { continue };
            if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            if let Some(code) = parse_number(value) {
                map.insert(key.to_string(), code);
            }
        }
        map
    })
}

/// Code → key name as the Python recorder names it: over the header's names in first-definition
/// order, the last name for a code wins (`{code: name for name, code in definitions.items()}`).
pub fn code_names() -> &'static HashMap<u16, String> {
    static NAMES: OnceLock<HashMap<u16, String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut order: Vec<String> = Vec::new();
        for line in HEADER.lines() {
            let Some(rest) = line.strip_prefix("#define") else { continue };
            let Some(name) = rest.split_whitespace().next().and_then(|n| n.strip_prefix("KEY_")) else { continue };
            if definitions().contains_key(name) && !order.iter().any(|o| o == name) {
                order.push(name.to_string());
            }
        }
        let mut names = HashMap::new();
        for name in order {
            if name != "MAX" {
                names.insert(definitions()[&name], name);
            }
        }
        names
    })
}

fn parse_number(value: &str) -> Option<u16> {
    // Python's regex takes the leading number (hex or decimal) followed by a word boundary.
    if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        let digits: String = hex.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        if digits.is_empty() || hex[digits.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            return None;
        }
        return u16::from_str_radix(&digits, 16).ok();
    }
    let digits: String = value.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || value[digits.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
        return None;
    }
    digits.parse().ok()
}

fn alias(part: &str) -> &str {
    match part {
        "CTRL" | "CONTROL" => "LEFTCTRL",
        "SHIFT" => "LEFTSHIFT",
        "ALT" => "LEFTALT",
        "SUPER" | "WIN" => "LEFTMETA",
        "ESC" | "ESCAPE" => "ESC",
        "RETURN" => "ENTER",
        "DEL" => "DELETE",
        other => other,
    }
}

/// "Ctrl+A" → [29, 30]. One key or a chord of up to five distinct keys.
pub fn key_codes(chord: &str) -> Result<Vec<u16>> {
    let definitions = definitions();
    let upper = chord.to_uppercase().replace(['{', '}'], "");
    let mut result = Vec::new();
    for part in upper.split('+') {
        let name = alias(part.trim());
        match definitions.get(name) {
            Some(&code) => result.push(code),
            None => {
                return Err(Error::msg(format!(
                    "Unknown key: {name}. Use names such as Ctrl+A, Enter, Space."
                )));
            }
        }
    }
    let mut distinct = result.clone();
    distinct.sort_unstable();
    distinct.dedup();
    if result.is_empty() || result.len() > 5 || distinct.len() != result.len() {
        return Err(Error::msg("Use one key or a chord of up to five distinct keys."));
    }
    Ok(result)
}

/// The key name for a code, for display ("LEFTCTRL" → "Ctrl").
pub fn key_name(code: u16) -> String {
    let preferred = match code {
        LEFTCTRL => Some("Ctrl"),
        LEFTSHIFT => Some("Shift"),
        LEFTALT => Some("Alt"),
        125 => Some("Super"),
        ESC => Some("Esc"),
        ENTER => Some("Enter"),
        _ => None,
    };
    if let Some(name) = preferred {
        return name.to_string();
    }
    let mut names: Vec<&String> =
        definitions().iter().filter(|(_, value)| **value == code).map(|(name, _)| name).collect();
    names.sort_by_key(|name| (name.len(), name.as_str().to_owned()));
    match names.first() {
        Some(name) => title_case(name),
        None => format!("Key {code}"),
    }
}

fn title_case(name: &str) -> String {
    let mut out = String::new();
    for (index, ch) in name.chars().enumerate() {
        if index == 0 { out.extend(ch.to_uppercase()) } else { out.extend(ch.to_lowercase()) }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_resolve_with_aliases() {
        assert_eq!(key_codes("Ctrl+A").unwrap(), vec![29, 30]);
        assert_eq!(key_codes("{Enter}").unwrap(), vec![28]);
        assert_eq!(key_codes("Shift+Tab").unwrap(), vec![42, 15]);
        assert_eq!(key_codes("esc").unwrap(), vec![1]);
        assert_eq!(key_codes("F12").unwrap(), vec![88]);
        assert_eq!(key_codes("Win+D").unwrap(), vec![125, 32]);
    }

    #[test]
    fn bad_chords_are_rejected() {
        assert!(key_codes("Ctrl+Ctrl").is_err());
        assert!(key_codes("Nope").unwrap_err().to_string().starts_with("Unknown key: NOPE."));
        assert!(key_codes("A+B+C+D+E+F").is_err());
    }

    #[test]
    fn names_for_display() {
        assert_eq!(key_name(29), "Ctrl");
        assert_eq!(key_name(30), "A");
        assert_eq!(key_name(57), "Space");
    }
}
