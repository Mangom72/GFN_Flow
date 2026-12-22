//! Input replacements (settings.json "remaps"): while a GFN game is in front, a key or a mouse
//! side button acts as another key, key combination or mouse button.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::keys::{LEFTALT, LEFTCTRL, LEFTSHIFT, key_codes, key_name};
use crate::pattern;
use crate::settings::Chord;
use crate::steps::BUTTONS;

pub const MAX: usize = 50;
/// The mouse buttons an input may turn into, as indexes into [`BUTTONS`], with their names.
pub const MOUSE: [(u8, &str); 5] =
    [(0, "Left click"), (1, "Right click"), (2, "Middle click"), (3, "Mouse4"), (4, "Mouse5")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// An evdev key code, as macros store keys.
    Key(u16),
    /// An index into [`BUTTONS`].
    Button(u8),
}

/// Modifier keys: Ctrl, Shift, Alt and Win, left and right.
pub fn is_modifier(code: u16) -> bool {
    matches!(code, LEFTCTRL | LEFTSHIFT | LEFTALT | 54 | 97 | 100 | 125 | 126)
}

/// "key:Ctrl+C" → its keys, "button:Left" → the button.
pub fn parse(text: &str) -> Option<Vec<Input>> {
    match text.split_once(':')? {
        ("key", chord) => Some(key_codes(chord).ok()?.into_iter().map(Input::Key).collect()),
        ("button", name) => {
            let index = BUTTONS.iter().position(|b| *b == name)? as u8;
            MOUSE.iter().any(|(b, _)| *b == index).then(|| vec![Input::Button(index)])
        }
        _ => None,
    }
}

pub fn key_text(codes: &[u16]) -> String {
    format!("key:{}", codes.iter().map(|c| key_name(*c)).collect::<Vec<_>>().join("+"))
}

pub fn button_text(button: u8) -> String {
    format!("button:{}", BUTTONS[button as usize])
}

/// The name to show for a stored input; mouse names are for translation.
pub fn title(text: &str) -> String {
    match parse(text).as_deref() {
        Some([Input::Button(button)]) => {
            MOUSE.iter().find(|(b, _)| b == button).map(|(_, name)| name.to_string()).unwrap_or_default()
        }
        Some(_) => text.trim_start_matches("key:").to_string(),
        None => String::new(),
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remap {
    /// The input that is replaced: one key, or a side button. Empty until chosen.
    #[serde(default)]
    pub from: String,
    /// What happens instead. Empty until chosen.
    #[serde(default)]
    pub to: String,
    /// The title pattern of its game; empty for every GFN game.
    #[serde(default)]
    pub title_re: String,
    /// The name of that game.
    #[serde(default)]
    pub game: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Open the F9 popup once the input is released.
    #[serde(default)]
    pub show_window: bool,
    /// Fields from newer versions, kept as they are.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Remap {
    fn default() -> Self {
        Remap {
            from: String::new(),
            to: String::new(),
            title_re: String::new(),
            game: String::new(),
            enabled: true,
            show_window: false,
            extra: Map::new(),
        }
    }
}

impl Remap {
    pub fn source(&self) -> Option<Input> {
        match parse(&self.from)?.as_slice() {
            [Input::Key(code)] => Some(Input::Key(*code)),
            [Input::Button(button @ (3 | 4))] => Some(Input::Button(*button)),
            _ => None,
        }
    }

    /// Ready to use: on, with both inputs chosen.
    pub fn rule(&self) -> Option<Rule> {
        if !self.enabled {
            return None;
        }
        Some(Rule { from: self.source()?, to: parse(&self.to)?, title_re: self.title_re.clone(), show_window: self.show_window })
    }

    fn valid(&self) -> bool {
        (self.from.is_empty() || self.source().is_some())
            && (self.to.is_empty() || parse(&self.to).is_some())
            && (self.title_re.is_empty() || (self.title_re.chars().count() <= 300 && pattern::is_valid(&self.title_re)))
            && self.game.chars().count() <= 100
    }
}

/// A replacement in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub from: Input,
    pub to: Vec<Input>,
    pub title_re: String,
    pub show_window: bool,
}

impl Rule {
    pub fn applies(&self, from: Input, title: &str) -> bool {
        self.from == from && (self.title_re.is_empty() || pattern::search(&self.title_re, title))
    }
}

pub fn read(value: &Value) -> Vec<Remap> {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

pub fn valid_saved(value: &Value) -> bool {
    serde_json::from_value::<Vec<Remap>>(value.clone()).is_ok_and(|list| list.len() <= MAX && list.iter().all(Remap::valid))
}

/// The rules in effect. A rule for one game goes before a rule for every game.
pub fn rules(list: &[Remap]) -> Vec<Rule> {
    let mut rules: Vec<Rule> = list.iter().filter_map(Remap::rule).collect();
    rules.sort_by_key(|r| r.title_re.is_empty());
    rules
}

/// The app shortcut chord that pressing `from` alone would be.
pub fn chord(from: Input) -> Option<Chord> {
    match from {
        Input::Key(code @ 59..=68) => Some((0, 0x70 + u32::from(code) - 59)),
        Input::Key(code @ (87 | 88)) => Some((0, 0x7a + u32::from(code) - 87)),
        Input::Button(button @ (3 | 4)) => Some((0, u32::from(button) + 2)),
        _ => None,
    }
}

/// Why entry `index` does nothing (or less than it seems), in display order of importance.
pub fn problem(list: &[Remap], index: usize, app_chords: &[Chord], macro_chords: &[Chord]) -> Option<&'static str> {
    let entry = &list[index];
    let from = entry.source()?;
    if let Some(chord) = chord(from) {
        if app_chords.contains(&chord) {
            return Some("This input is an app shortcut in Settings, so it is not replaced.");
        }
        if macro_chords.contains(&chord) {
            return Some("A macro uses this input as its shortcut. In that game the macro runs instead.");
        }
    }
    let same = |other: &Remap| other.enabled && other.source() == Some(from) && other.title_re == entry.title_re;
    (entry.enabled && list[..index].iter().any(same)).then_some("Another replacement above already uses this input.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn remap(from: &str, to: &str, title_re: &str) -> Remap {
        Remap { from: from.into(), to: to.into(), title_re: title_re.into(), ..Remap::default() }
    }

    #[test]
    fn inputs_round_trip() {
        assert_eq!(parse("key:Ctrl+C"), Some(vec![Input::Key(29), Input::Key(46)]));
        assert_eq!(parse("button:Side"), Some(vec![Input::Button(3)]));
        for bad in ["", "key:", "key:Nope", "button:Task", "text:a", "Q"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(key_text(&[29, 46]), "key:Ctrl+C");
        // Every key the keyboard can send survives saving under its display name.
        for code in (1..=88).filter(|c| !matches!(c, 84 | 85)).chain(96..=111).chain(183..=194) {
            assert_eq!(parse(&key_text(&[code])), Some(vec![Input::Key(code)]), "{code} {}", key_name(code));
        }
        for (button, name) in MOUSE {
            assert_eq!(title(&button_text(button)), name);
        }
        assert_eq!(title("key:Ctrl+C"), "Ctrl+C");
    }

    #[test]
    fn saved_lists_are_checked() {
        assert!(valid_saved(&json!([])));
        assert!(valid_saved(&json!([{}, {"from": "key:Q", "to": "button:Left", "future": 1}])));
        assert!(valid_saved(&json!([{"from": "button:Side", "to": "key:Ctrl+C", "title_re": "(?i)silver"}])));
        assert!(!valid_saved(&json!([{"from": "key:Ctrl+Q"}])));
        assert!(!valid_saved(&json!([{"from": "button:Left"}])));
        assert!(!valid_saved(&json!([{"to": "key:Nope"}])));
        assert!(!valid_saved(&json!([{"title_re": "("}])));
        assert!(!valid_saved(&json!({})));
        assert!(!valid_saved(&json!(vec![json!({}); MAX + 1])));
        let kept = serde_json::to_value(read(&json!([{"future": 1}]))).unwrap();
        assert_eq!(kept[0]["future"], json!(1));
    }

    #[test]
    fn a_rule_for_the_game_wins() {
        let mut off = remap("key:E", "key:R", "");
        off.enabled = false;
        let list = [remap("key:Q", "key:W", ""), remap("key:Q", "button:Left", "(?i)silver"), off, remap("key:Z", "", "")];
        let rules = rules(&list);
        assert_eq!(rules.len(), 2);
        let find = |title: &str| rules.iter().find(|r| r.applies(Input::Key(16), title)).unwrap().to.clone();
        assert_eq!(find("Silver Palace"), vec![Input::Button(0)]);
        assert_eq!(find("Other"), vec![Input::Key(17)]);
    }

    #[test]
    fn problems_name_the_conflict() {
        let list = [remap("key:F9", "key:W", ""), remap("button:Side", "key:W", ""), remap("key:F9", "key:E", ""), remap("key:Q", "", "")];
        assert!(problem(&list, 0, &[(0, 0x78)], &[]).unwrap().contains("app shortcut"));
        assert!(problem(&list, 1, &[], &[(0, 5)]).unwrap().contains("macro"));
        assert!(problem(&list, 2, &[], &[]).unwrap().contains("above"));
        assert_eq!(problem(&list, 0, &[], &[]), None);
        assert_eq!(problem(&list, 3, &[(0, 0x78)], &[(0, 5)]), None);
        assert_eq!(chord(Input::Key(88)), Some((0, 0x7b)));
        assert_eq!(chord(Input::Button(4)), Some((0, 6)));
    }
}
