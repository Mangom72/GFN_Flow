//! Game title patterns, compiled the way the Python app compiles them: an inline `(?i)`
//! anywhere is removed (AutoHotkey allowed it mid-pattern) and the whole pattern is
//! case-insensitive. fancy-regex keeps Python features such as lookarounds working.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use fancy_regex::Regex;

fn cache() -> &'static Mutex<HashMap<String, Option<Arc<Regex>>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Regex>>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The compiled pattern, or None when it is not a valid regular expression.
pub fn compile(pattern: &str) -> Option<Arc<Regex>> {
    let mut cache = cache().lock().unwrap();
    if let Some(found) = cache.get(pattern) {
        return found.clone();
    }
    let compiled = Regex::new(&format!("(?i){}", pattern.replace("(?i)", ""))).ok().map(Arc::new);
    if cache.len() > 512 {
        cache.clear();
    }
    cache.insert(pattern.to_string(), compiled.clone());
    compiled
}

pub fn is_valid(pattern: &str) -> bool {
    compile(pattern).is_some()
}

/// Python's `re.search(pattern, text, re.I)`; invalid patterns never match.
pub fn search(pattern: &str, text: &str) -> bool {
    compile(pattern).is_some_and(|regex| regex.is_match(text).unwrap_or(false))
}

/// A regex that is fixed in the source, compiled once.
pub fn fixed(source: &'static str) -> &'static Regex {
    static FIXED: OnceLock<Mutex<HashMap<&'static str, &'static Regex>>> = OnceLock::new();
    let mut map = FIXED.get_or_init(Default::default).lock().unwrap();
    map.entry(source)
        .or_insert_with(|| Box::leak(Box::new(Regex::new(source).expect("fixed regex"))))
}

/// `re.sub(source, "", text)` for a fixed regex.
pub fn remove(source: &'static str, text: &str) -> String {
    fixed(source).replace_all(text, "").into_owned()
}

/// Python's `re.escape` (3.7+), character for character: saved game patterns built by either
/// app must be identical strings, because the pattern is a game's identity in library.json.
pub fn escape(text: &str) -> String {
    const SPECIAL: &str = "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c";
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if SPECIAL.contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_flag_anywhere_is_case_insensitive() {
        assert!(search("스타\\s*레일|(?i)star\\s*rail", "Honkai: STAR RAIL"));
        assert!(search("스타\\s*레일|(?i)star\\s*rail", "붕괴: 스타 레일"));
        assert!(!search("(?i)zenless", "Star Rail"));
    }

    #[test]
    fn invalid_patterns_never_match() {
        assert!(!is_valid("("));
        assert!(!search("(", "("));
    }

    #[test]
    fn escape_matches_literal_text() {
        let pattern = escape("Game (Beta) 1.0+");
        assert!(search(&format!("^{pattern}$"), "Game (Beta) 1.0+"));
    }
}
