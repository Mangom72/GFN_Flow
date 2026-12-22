//! The private, versioned macro library (library.json). Same schema and rules as the
//! earlier Python version, whose files open unchanged.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::detection::{Window, branded_title, game_name, game_title, native_class};
use crate::pattern::{self, escape};
use crate::profiles::Profile;
use crate::settings::shortcut_error;
use crate::steps::{Action, parse_step};
use crate::{Error, Result};

pub const VERSION: i64 = 2;
pub const PRIMARY_ACCOUNT: &str = "primary";
pub const MAX_EXTRA_ACCOUNTS: usize = 15;
pub const TYPES: [(&str, &str); 2] = [("login", "Login Macros"), ("normal", "Normal Macros")];
/// Whether the F9 popup opens after a macro runs.
pub const AFTER_RUN: [(&str, &str); 3] =
    [("", "Same as Settings"), ("show", "Open the window"), ("hide", "Do not open the window")];

fn yes() -> bool {
    true
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginAccount {
    pub id: String,
    pub label: String,
    pub account_key: String,
    pub credential_key: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Macro {
    pub id: String,
    pub name: String,
    pub game: String,
    pub title_re: String,
    pub kind: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub auto: bool,
    pub repeat: i64,
    pub repeat_delay: i64,
    pub step_delay: i64,
    /// Random delay: each wait and delay varies by up to this percent (0–50). Left out of the
    /// file while 0, so macros stay as the Python app wrote them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub jitter: i64,
    pub ref_width: i64,
    pub ref_height: i64,
    #[serde(default)]
    pub source_profile: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub shortcut: String,
    /// Daily run time "HH:MM" of a normal macro (schedule.rs); left out of the file while unset.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub schedule: String,
    /// Whether the F9 popup opens after a run: "show", "hide", or empty to follow Settings. Left
    /// out of the file while empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after_run: String,
    #[serde(default)]
    pub credential_key: String,
    #[serde(default)]
    pub account_key: String,
    #[serde(default)]
    pub login_limit: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_accounts: Vec<LoginAccount>,
    pub steps: Vec<String>,
    /// Fields from newer versions, kept as they are.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Macro {
    pub fn is_login(&self) -> bool {
        self.kind == "login"
    }

    /// Whether the F9 popup opens once a run completes; `default` is the setting for normal macros.
    pub fn opens_window(&self, default: bool) -> bool {
        match self.after_run.as_str() {
            "show" => true,
            "hide" => false,
            _ => default && !self.is_login(),
        }
    }

    /// The display name of its game.
    pub fn game_key(&self) -> String {
        let name = game_name(&self.game);
        if name.is_empty() { self.game.clone() } else { name }
    }

    pub fn actions(&self) -> Result<Vec<Action>> {
        self.steps.iter().map(|s| parse_step(s)).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameEntry {
    pub name: String,
    pub title_re: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryData {
    pub version: i64,
    pub macros: Vec<Macro>,
    #[serde(default)]
    pub trash: Vec<Macro>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games: Option<Vec<GameEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blacklist: Option<Vec<GameEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forgotten_game_rules: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for LibraryData {
    fn default() -> Self {
        LibraryData {
            version: VERSION,
            macros: Vec::new(),
            trash: Vec::new(),
            games: None,
            blacklist: None,
            forgotten_game_rules: None,
            extra: Map::new(),
        }
    }
}

/// Python-style type checks on raw JSON, giving the same messages before deserializing.
fn check_macro_value(value: &Value) -> Result<()> {
    let Some(object) = value.as_object() else { return Err(Error::msg("Expected a macro object.")) };
    for key in ["id", "name", "game", "title_re", "kind"] {
        if !object.get(key).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
            return Err(Error::msg("Name, game, title pattern, and macro type are required."));
        }
    }
    for field in ["hidden", "auto", "enabled"] {
        if object.get(field).is_some_and(|v| !v.is_boolean()) {
            return Err(Error::msg(format!("{field} must be true or false.")));
        }
    }
    for field in ["repeat", "ref_width", "ref_height", "repeat_delay", "step_delay"] {
        if !object.get(field).is_some_and(|v| v.is_i64()) {
            return Err(Error::msg(format!("{field} must be an integer.")));
        }
    }
    if !object.get("steps").is_some_and(Value::is_array) {
        return Err(Error::msg("Add between 1 and 1000 actions."));
    }
    if object.get("steps").and_then(Value::as_array).is_some_and(|s| s.iter().any(|v| !v.is_string())) {
        return Err(Error::msg("Every action must have a value."));
    }
    for field in ["source_profile", "user", "credential_key", "account_key", "description", "shortcut"] {
        if object.get(field).is_some_and(|v| !v.is_string()) {
            return Err(Error::msg(if field == "shortcut" {
                "Macro shortcuts use F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift.".to_string()
            } else {
                format!("{field} must be text.")
            }));
        }
    }
    if object.contains_key("password") {
        return Err(Error::msg("Passwords belong in the keyring, never in macro files."));
    }
    if object.get("login_accounts").is_some_and(|v| !v.is_array()) {
        return Err(Error::msg("Too many login profiles."));
    }
    if object.get("login_limit").is_some_and(|v| !v.is_i64()) {
        return Err(Error::msg("Login-only action count must fit the action sequence; 0 runs all actions."));
    }
    Ok(())
}

pub fn macro_from_value(value: &Value) -> Result<Macro> {
    check_macro_value(value)?;
    let mut object = value.as_object().cloned().unwrap_or_default();
    if let Some(Value::Array(accounts)) = object.get("login_accounts") {
        for entry in accounts {
            let ok = entry.as_object().is_some_and(|e| {
                let mut keys: Vec<&str> = e.keys().map(String::as_str).collect();
                keys.sort_unstable();
                keys == ["account_key", "credential_key", "id", "label"] && e.values().all(Value::is_string)
            });
            if !ok {
                return Err(Error::msg("Invalid login profile."));
            }
        }
    }
    object.remove("password");
    let parsed: Macro = serde_json::from_value(Value::Object(object))?;
    validate(&parsed)?;
    Ok(parsed)
}

fn is_hex32(text: &str) -> bool {
    text.len() == 32 && text.chars().all(|c| matches!(c, 'a'..='f' | '0'..='9'))
}

fn printable(text: &str) -> bool {
    text.chars().all(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}' | '\u{85}' | '\u{ad}'))
}

pub fn validate(m: &Macro) -> Result<()> {
    if [&m.id, &m.name, &m.game, &m.title_re, &m.kind].iter().any(|s| s.trim().is_empty()) {
        return Err(Error::msg("Name, game, title pattern, and macro type are required."));
    }
    if m.name.chars().count() > 100 || m.game.chars().count() > 100 || m.title_re.chars().count() > 300 {
        return Err(Error::msg("Name/game must fit 100 characters; title pattern 300."));
    }
    if m.kind != "login" && m.kind != "normal" {
        return Err(Error::msg("Macro type must be login or normal."));
    }
    if !pattern::is_valid(&m.title_re) {
        return Err(Error::msg("Invalid game title pattern."));
    }
    if !(1..=100).contains(&m.repeat) || !(1..=10000).contains(&m.ref_width) || !(1..=10000).contains(&m.ref_height) {
        return Err(Error::msg("Repeat must be 1–100; reference dimensions 1–10000."));
    }
    if !(0..=600_000).contains(&m.repeat_delay) || !(0..=10_000).contains(&m.step_delay) {
        return Err(Error::msg("Repeat delay must be 0–600000ms; step delay 0–10000ms."));
    }
    crate::schedule::parse(&m.schedule)?;
    if !m.schedule.is_empty() && m.kind != "normal" {
        return Err(Error::msg("Only normal macros can run on a schedule."));
    }
    if !AFTER_RUN.iter().any(|(value, _)| *value == m.after_run) {
        return Err(Error::msg("The window choice after a run must be show, hide or empty."));
    }
    if !(0..=50).contains(&m.jitter) {
        return Err(Error::msg("Random delay must be 0–50%."));
    }
    if !(1..=1000).contains(&m.steps.len()) {
        return Err(Error::msg("Add between 1 and 1000 actions."));
    }
    for step in &m.steps {
        match parse_step(step)? {
            Action::Click(x, y) | Action::Move(x, y) if x > m.ref_width || y > m.ref_height => {
                return Err(Error::msg("Click coordinates must fit the reference dimensions."));
            }
            _ => {}
        }
    }
    if shortcut_error("macro", &m.shortcut).is_some() {
        return Err(Error::msg("Macro shortcuts use F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift."));
    }
    if m.extra.contains_key("password") {
        return Err(Error::msg("Passwords belong in the keyring, never in macro files."));
    }
    if m.login_accounts.len() > MAX_EXTRA_ACCOUNTS {
        return Err(Error::msg("Too many login profiles."));
    }
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    for entry in &m.login_accounts {
        let label = entry.label.trim();
        let valid = is_hex32(&entry.id)
            && (1..=40).contains(&label.chars().count())
            && printable(&entry.label)
            && entry.account_key.strip_prefix("auto-macro-").and_then(|r| r.strip_suffix("-account")).is_some_and(is_hex32)
            && entry.credential_key.strip_prefix("auto-macro-").and_then(|r| r.strip_suffix("-password")).is_some_and(is_hex32)
            && !ids.contains(&entry.id)
            && !names.contains(&entry.label.to_lowercase());
        if !valid {
            return Err(Error::msg("Invalid login profile."));
        }
        ids.insert(entry.id.clone());
        names.insert(entry.label.to_lowercase());
    }
    if m.auto && (m.kind != "login" || m.repeat != 1) {
        return Err(Error::msg("First-F9 auto login requires a login macro with one repeat."));
    }
    if !(0..=m.steps.len() as i64).contains(&m.login_limit) {
        return Err(Error::msg("Login-only action count must fit the action sequence; 0 runs all actions."));
    }
    Ok(())
}

pub fn validate_game_entries(games: &Value) -> Result<Vec<GameEntry>> {
    let Some(list) = games.as_array() else { return Err(Error::msg("Saved games must be a list.")) };
    let mut result = Vec::new();
    for game in list {
        let entry = game.as_object().filter(|o| o.len() == 2).and_then(|o| {
            let name = o.get("name")?.as_str()?;
            let title_re = o.get("title_re")?.as_str()?;
            Some(GameEntry { name: name.into(), title_re: title_re.into() })
        });
        let Some(entry) = entry.filter(|e| {
            (1..=100).contains(&e.name.chars().count()) && (1..=300).contains(&e.title_re.chars().count())
        }) else {
            return Err(Error::msg("Saved games require a name and title pattern."));
        };
        if !pattern::is_valid(&entry.title_re) {
            return Err(Error::msg("Invalid saved game title pattern."));
        }
        result.push(entry);
    }
    Ok(result)
}

/// Migrate stored types (never names) and validate before changing any file.
pub fn read_library(data: &Value) -> Result<LibraryData> {
    let version = data.get("version").and_then(Value::as_i64);
    let Some(object) = data.as_object().filter(|_| matches!(version, Some(1) | Some(VERSION))) else {
        return Err(Error::msg("Unsupported macro library version. Original file was preserved."));
    };
    let mut object = object.clone();
    object.entry("trash").or_insert(Value::Array(Vec::new()));
    if !["macros", "trash"].iter().all(|k| object.get(*k).is_some_and(Value::is_array)) {
        return Err(Error::msg("A macro library needs macros and trash lists."));
    }
    let mut lists: [Vec<Macro>; 2] = [Vec::new(), Vec::new()];
    for (index, key) in ["macros", "trash"].iter().enumerate() {
        for value in object[*key].as_array().unwrap() {
            let mut value = value.clone();
            if version == Some(1) && value.get("kind").and_then(Value::as_str) == Some("sequence") {
                value["kind"] = Value::String("normal".into());
            }
            lists[index].push(macro_from_value(&value)?);
        }
    }
    let games = object.get("games").map(validate_game_entries).transpose()?;
    let blacklist = object.get("blacklist").map(validate_game_entries).transpose()?;
    let forgotten = match object.get("forgotten_game_rules") {
        None => None,
        Some(Value::Array(rules)) if rules.iter().all(Value::is_string) => {
            Some(rules.iter().map(|r| r.as_str().unwrap().to_string()).collect())
        }
        Some(_) => return Err(Error::msg("Forgotten game rules must be a list of strings.")),
    };
    for key in ["version", "macros", "trash", "games", "blacklist", "forgotten_game_rules"] {
        object.remove(key);
    }
    let [macros, trash] = lists;
    Ok(LibraryData { version: VERSION, macros, trash, games, blacklist, forgotten_game_rules: forgotten, extra: object })
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub fn new_macro(kind: &str) -> Result<Macro> {
    let kind = if kind == "sequence" { "normal" } else { kind };
    if kind != "login" && kind != "normal" {
        return Err(Error::msg("Macro type must be login or normal."));
    }
    let id = new_id();
    let login = kind == "login";
    Ok(Macro {
        credential_key: format!("auto-macro-{id}"),
        id,
        name: if login { "New login" } else { "New macro" }.into(),
        game: String::new(),
        title_re: String::new(),
        kind: kind.into(),
        description: String::new(),
        hidden: false,
        enabled: true,
        auto: false,
        repeat: 1,
        repeat_delay: 500,
        step_delay: 15,
        jitter: 0,
        ref_width: 1920,
        ref_height: 1080,
        source_profile: String::new(),
        user: String::new(),
        shortcut: String::new(),
        schedule: String::new(),
        after_run: String::new(),
        account_key: String::new(),
        login_limit: 0,
        login_accounts: Vec::new(),
        steps: if login { vec!["id".into(), "tab".into(), "pw".into(), "enter".into()] } else { vec!["wait:500".into()] },
        extra: Map::new(),
    })
}

/// Write JSON privately and atomically, formatted like Python's json.dump(indent=2).
pub fn atomic_write(path: &Path, data: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("data");
    let temporary = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(serde_json::to_string_pretty(data)?.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })?;
    Ok(())
}

/// Access to the system credential store (Windows Credential Manager, Secret Service).
pub trait Secrets {
    fn get(&self, key: &str) -> Result<String>;
    fn store(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// The profile a run resolves to: the macro's own data, or the legacy profile it references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub profile: Profile,
}

pub struct Library {
    pub path: PathBuf,
    pub data: LibraryData,
    pub source_profiles: Vec<Profile>,
    /// The app-wide shortcuts from Settings; no macro may take one.
    pub reserved_shortcuts: BTreeSet<String>,
    /// Incremented on every save, so the app can rebind macro shortcuts.
    pub revision: u64,
}

fn legacy_login_limit(steps: &[String]) -> i64 {
    steps
        .iter()
        .position(|s| s.strip_prefix("wait:").and_then(|v| v.trim().parse::<i64>().ok()).is_some_and(|ms| ms >= 2000))
        .unwrap_or(0) as i64
}

impl Library {
    /// Open the library, migrating a version 1 file (kept as library.v1.bak).
    pub fn open(path: impl Into<PathBuf>, profiles: Vec<Profile>) -> Result<Self> {
        let path = path.into();
        let mut library = Library {
            path: path.clone(),
            data: LibraryData::default(),
            source_profiles: profiles.clone(),
            reserved_shortcuts: BTreeSet::new(),
            revision: 0,
        };
        if path.exists() {
            let text = std::fs::read_to_string(&path)?;
            let original: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
            library.data = read_library(&original)?;
            if original.get("version").and_then(Value::as_i64) != Some(VERSION) {
                let backup = path.with_extension("v1.bak");
                if !backup.exists() {
                    std::fs::copy(&path, &backup)?;
                }
                library.save()?;
            }
        } else {
            library.import_legacy(&profiles)?;
        }
        if library.update_game_names(&profiles) {
            library.save()?;
        }
        Ok(library)
    }

    /// An in-memory library for tests and previews; save() still writes to `path`.
    pub fn from_data(path: impl Into<PathBuf>, data: LibraryData) -> Self {
        Library { path: path.into(), data, source_profiles: Vec::new(), reserved_shortcuts: BTreeSet::new(), revision: 0 }
    }

    pub fn macros(&self) -> &[Macro] {
        &self.data.macros
    }

    pub fn trash(&self) -> &[Macro] {
        &self.data.trash
    }

    pub fn games(&self) -> &[GameEntry] {
        self.data.games.as_deref().unwrap_or(&[])
    }

    pub fn blacklist(&self) -> &[GameEntry] {
        self.data.blacklist.as_deref().unwrap_or(&[])
    }

    fn forgotten(&self) -> &[String] {
        self.data.forgotten_game_rules.as_deref().unwrap_or(&[])
    }

    pub fn save(&mut self) -> Result<()> {
        if self.path.exists() {
            let backup = self.path.with_extension("json.bak");
            let _ = std::fs::copy(&self.path, &backup);
        }
        atomic_write(&self.path, &serde_json::to_value(&self.data)?)?;
        self.revision += 1;
        Ok(())
    }

    pub fn game_is_blocked(&self, name: &str, pattern: Option<&str>) -> bool {
        let name = name.to_lowercase();
        self.blacklist().iter().any(|g| g.name.to_lowercase() == name || Some(g.title_re.as_str()) == pattern)
    }

    pub fn window_is_blocked(&self, window: &Window, profile: Option<&Profile>) -> bool {
        if self.game_is_blocked(&game_name(&window.title), None) {
            return true;
        }
        match profile {
            Some(profile) => self.game_is_blocked(&game_name(&profile.name), Some(&profile.title_re)),
            None => self.blacklist().iter().any(|g| pattern::search(&g.title_re, &window.title)),
        }
    }

    pub fn move_game(&mut self, name: &str, from_blacklist: bool, restore: bool) -> Result<()> {
        let wanted = name.to_lowercase();
        let source = if from_blacklist { self.blacklist().to_vec() } else { self.games().to_vec() };
        let (moved, kept): (Vec<GameEntry>, Vec<GameEntry>) =
            source.into_iter().partition(|g| g.name.to_lowercase() == wanted);
        if moved.is_empty() {
            return Err(Error::msg("Choose a game first."));
        }
        let previous = self.data.clone();
        if from_blacklist {
            self.data.blacklist = Some(kept);
            if restore {
                let rules: BTreeSet<String> = self.games().iter().map(|g| g.title_re.clone()).collect();
                let mut games = self.games().to_vec();
                games.extend(moved.into_iter().filter(|g| !rules.contains(&g.title_re)));
                self.data.games = Some(games);
            } else {
                // Loading presets at startup must not undo a removal without a restore.
                let mut rules = self.forgotten().to_vec();
                for game in &moved {
                    if !rules.contains(&game.title_re) {
                        rules.push(game.title_re.clone());
                    }
                }
                self.data.forgotten_game_rules = Some(rules);
            }
        } else {
            self.data.games = Some(kept);
            let mut blacklist = self.blacklist().to_vec();
            blacklist.extend(moved);
            self.data.blacklist = Some(blacklist);
        }
        self.save().inspect_err(|_| self.data = previous)
    }

    pub fn remember_game(&mut self, name: &str, pattern_text: &str) -> bool {
        let name = game_name(name);
        if name.is_empty()
            || name.chars().count() > 100
            || pattern_text.is_empty()
            || pattern_text.chars().count() > 300
            || self.game_is_blocked(&name, Some(pattern_text))
        {
            return false;
        }
        let existing = self.games().iter().position(|g| g.title_re == pattern_text);
        let mut changed = existing.is_none_or(|i| self.games()[i].name != name);
        if self.forgotten().iter().any(|r| r == pattern_text) {
            let rules = self.forgotten().iter().filter(|r| *r != pattern_text).cloned().collect();
            self.data.forgotten_game_rules = Some(rules);
            changed = true;
        }
        let games = self.data.games.get_or_insert_with(Vec::new);
        match existing {
            None => games.push(GameEntry { name: name.clone(), title_re: pattern_text.into() }),
            Some(index) if changed => games[index].name = name.clone(),
            _ => {}
        }
        for m in self.data.macros.iter_mut().chain(self.data.trash.iter_mut()) {
            if m.title_re == pattern_text && m.game != name {
                let old = std::mem::replace(&mut m.game, name.clone());
                if m.name == format!("{old} login") {
                    m.name = format!("{name} login").chars().take(100).collect();
                }
                changed = true;
            }
        }
        changed
    }

    /// Migrate display names without touching legacy source or credential identities.
    pub fn update_game_names(&mut self, profiles: &[Profile]) -> bool {
        let mut pairs: Vec<(String, String)> = self.games().iter().map(|g| (g.name.clone(), g.title_re.clone())).collect();
        pairs.extend(profiles.iter().map(|p| (p.name.clone(), p.title_re.clone())));
        pairs.extend(self.data.macros.iter().chain(&self.data.trash).map(|m| (m.game.clone(), m.title_re.clone())));
        let mut changed = false;
        for (name, pattern_text) in pairs {
            // A name observed in the actual title takes precedence over a preset.
            let entry = self.games().iter().find(|g| g.title_re == pattern_text).map(|g| g.name.clone());
            if entry.is_none() && self.forgotten().contains(&pattern_text) {
                continue;
            }
            changed = self.remember_game(&entry.unwrap_or(name), &pattern_text) || changed;
        }
        changed
    }

    pub fn remember_detected(&mut self, games: &[(Window, Option<Profile>)]) -> Result<bool> {
        let mut changed = false;
        for (window, profile) in games {
            if self.window_is_blocked(window, profile.as_ref()) {
                continue;
            }
            let mut name = game_name(&window.title);
            if let Some(profile) = profile {
                // Never replace a preset name with a browser page's heading.
                if !branded_title(&window.title) && !native_class(&window.window_class) {
                    name = game_name(&profile.name);
                }
            }
            let pattern_text = match profile {
                Some(p) => p.title_re.clone(),
                None => Self::game_pattern(&window.title),
            };
            changed = self.remember_game(&name, &pattern_text) || changed;
        }
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    /// A title pattern for a newly seen game, identical to the Python app's.
    pub fn game_pattern(title: &str) -> String {
        format!(
            r"^(?:GeForce\s*NOW\s*(?:[-–—:]\s*)?)?{}(?:\s+[-–—]\s+(?:GeForce\s*NOW|Chromium|Google Chrome|Mozilla Firefox))?$",
            escape(&game_title(title))
        )
    }

    /// (name, pattern) pairs for the editor's game list.
    pub fn game_options(&self, profiles: &[Profile]) -> Vec<(String, String)> {
        let forgotten: BTreeSet<&String> = self.forgotten().iter().collect();
        let mut seen: Vec<(String, String)> = Vec::new();
        let candidates = self
            .games()
            .iter()
            .map(|g| (g.name.clone(), g.title_re.clone()))
            .chain(profiles.iter().map(|p| (game_name(&p.name), p.title_re.clone())))
            .chain(self.data.macros.iter().map(|m| (m.game.clone(), m.title_re.clone())));
        for (name, pattern_text) in candidates {
            if !name.is_empty()
                && !pattern_text.is_empty()
                && !forgotten.contains(&pattern_text)
                && !self.game_is_blocked(&game_name(&name), Some(&pattern_text))
                && !seen.iter().any(|(_, p)| *p == pattern_text)
            {
                seen.push((name, pattern_text));
            }
        }
        seen
    }

    pub fn import_legacy(&mut self, profiles: &[Profile]) -> Result<usize> {
        let known: BTreeSet<String> = self.data.macros.iter().chain(&self.data.trash).map(|m| m.id.clone()).collect();
        let mut count = 0;
        for profile in profiles {
            let digest = Sha256::digest(profile.name.as_bytes());
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            let id = format!("legacy-{}", &hex[..16]);
            if known.contains(&id) {
                continue;
            }
            let mut m = new_macro("login")?;
            m.id = id;
            m.name = format!("{} login", profile.name);
            m.game = profile.name.clone();
            m.title_re = profile.title_re.clone();
            m.source_profile = profile.name.clone();
            m.credential_key = profile.credential_key.clone();
            m.steps = profile.steps.clone();
            m.ref_width = profile.ref_width;
            m.ref_height = profile.ref_height;
            m.auto = true;
            m.description = "Imported login. Account and actions follow the original profile until edited.".into();
            m.login_limit = legacy_login_limit(&profile.steps);
            validate(&m)?;
            self.data.macros.push(m);
            count += 1;
        }
        self.save()?;
        Ok(count)
    }

    pub fn get(&self, id: &str) -> Option<&Macro> {
        self.data.macros.iter().find(|m| m.id == id)
    }

    fn index(&self, id: &str) -> Result<usize> {
        self.data.macros.iter().position(|m| m.id == id).ok_or_else(|| Error::msg("This macro is no longer available."))
    }

    /// Why `m` cannot use its shortcut. Macros of different games may share a key.
    pub fn shortcut_conflict(&self, m: &Macro) -> Option<String> {
        if m.shortcut.is_empty() {
            return None;
        }
        if self.reserved_shortcuts.contains(&m.shortcut) {
            return Some("That key is already an app shortcut in Settings. Choose another key.".into());
        }
        self.shortcut_owner(m).map(|other| format!("\"{}\" already uses {} for this game.", other.name, m.shortcut))
    }

    /// Another macro of the same game that already uses `m`'s shortcut.
    pub fn shortcut_owner(&self, m: &Macro) -> Option<&Macro> {
        let game = m.game_key();
        self.data
            .macros
            .iter()
            .find(|o| !m.shortcut.is_empty() && o.id != m.id && o.shortcut == m.shortcut && o.game_key() == game)
    }

    pub fn macro_using(&self, label: &str) -> Option<&Macro> {
        self.data.macros.iter().find(|m| !label.is_empty() && m.shortcut == label)
    }

    pub fn put(&mut self, m: Macro) -> Result<Macro> {
        validate(&m)?;
        let mut m = m;
        m.game = m.game_key();
        if let Some(conflict) = self.shortcut_conflict(&m) {
            return Err(Error::Message(conflict));
        }
        if m.auto {
            // Only one auto-login choice for each named game.
            for other in &mut self.data.macros {
                if (other.game == m.game || other.title_re == m.title_re) && other.id != m.id {
                    other.auto = false;
                }
            }
        }
        match self.data.macros.iter().position(|o| o.id == m.id) {
            Some(index) => self.data.macros[index] = m.clone(),
            None => self.data.macros.push(m.clone()),
        }
        self.remember_game(&m.game, &m.title_re);
        self.update_game_names(&[]);
        self.save()?;
        Ok(m)
    }

    pub fn hide(&mut self, id: &str) -> Result<()> {
        let index = self.index(id)?;
        self.data.macros[index].hidden = !self.data.macros[index].hidden;
        self.save()
    }

    pub fn delete(&mut self, id: &str) -> Result<()> {
        let index = self.index(id)?;
        let m = self.data.macros.remove(index);
        self.data.trash.push(m);
        self.save()
    }

    pub fn restore(&mut self, id: &str) -> Result<()> {
        let index = self
            .data
            .trash
            .iter()
            .position(|m| m.id == id)
            .ok_or_else(|| Error::msg("This macro is no longer available."))?;
        let mut m = self.data.trash.remove(index);
        m.auto = false;
        if self.shortcut_conflict(&m).is_some() {
            m.shortcut.clear(); // Its key went to another macro while it was in the trash.
        }
        self.put(m).map(|_| ())
    }

    pub fn duplicate(&mut self, id: &str) -> Result<Macro> {
        let mut m = self.get(id).cloned().ok_or_else(|| Error::msg("This macro is no longer available."))?;
        m.login_accounts.clear();
        m.id = new_id();
        m.name = format!("{} copy", m.name);
        m.auto = false;
        m.hidden = false;
        m.shortcut.clear();
        self.put(m)
    }

    pub fn matching(&self, title: &str, include_hidden: bool) -> Vec<&Macro> {
        self.data
            .macros
            .iter()
            .filter(|m| m.enabled && (include_hidden || !m.hidden) && pattern::search(&m.title_re, title))
            .collect()
    }

    pub fn auto_for(&self, title: &str) -> Option<&Macro> {
        self.matching(title, false).into_iter().find(|m| m.auto && m.is_login())
    }

    pub fn login_choices(&self, m: &Macro) -> Vec<(String, String)> {
        if !m.is_login() || m.login_accounts.is_empty() {
            return Vec::new();
        }
        let mut choices = vec![(PRIMARY_ACCOUNT.to_string(), "Primary account".to_string())];
        choices.extend(m.login_accounts.iter().map(|e| (e.id.clone(), e.label.clone())));
        choices
    }

    pub fn primary_registered(&self, m: &Macro) -> bool {
        !m.account_key.is_empty()
            || !m.user.is_empty()
            || self.source_profiles.iter().any(|p| p.name == m.source_profile && !p.user.is_empty())
    }

    pub fn store_secret(secrets: &dyn Secrets, kind: &str, value: &str) -> Result<String> {
        let key = format!("auto-macro-{}-{kind}", new_id());
        secrets.store(&key, value)?;
        Ok(key)
    }

    pub fn save_login_credentials(&mut self, secrets: &dyn Secrets, id: &str, account: &str, password: &str) -> Result<()> {
        let index = self.index(id)?;
        let m = self.data.macros[index].clone();
        if !m.is_login() {
            return Err(Error::msg("Choose a login macro."));
        }
        if account.is_empty() {
            return Err(Error::msg("Enter a login ID or email."));
        }
        let profile = self.resolved_profile(secrets, &m, false, None)?;
        let password_key = if !password.is_empty() {
            Self::store_secret(secrets, "password", password)?
        } else {
            let key = profile.credential_key.clone();
            if key.is_empty() || secrets.get(&key).map(|s| s.is_empty()).unwrap_or(true) {
                return Err(Error::msg("Enter a password to register these credentials."));
            }
            key
        };
        let account_key = Self::store_secret(secrets, "account", account)?;
        let mut updated = m.clone();
        updated.user.clear();
        updated.credential_key = password_key;
        updated.account_key = account_key;
        self.data.macros[index] = updated;
        self.save().inspect_err(|_| self.data.macros[index] = m)
    }

    pub fn save_extra_account(
        &mut self,
        secrets: &dyn Secrets,
        macro_id: &str,
        account_id: &str,
        label: &str,
        account: &str,
        password: &str,
    ) -> Result<String> {
        let index = self.index(macro_id)?;
        let m = self.data.macros[index].clone();
        if !m.is_login() {
            return Err(Error::msg("Choose a login macro."));
        }
        let previous = m.login_accounts.iter().find(|e| e.id == account_id).cloned();
        if !account_id.is_empty() && previous.is_none() {
            return Err(Error::msg("This login profile is no longer available."));
        }
        if previous.is_none() && !self.primary_registered(&m) {
            return Err(Error::msg("Save the primary account first."));
        }
        if previous.is_none() && m.login_accounts.len() >= MAX_EXTRA_ACCOUNTS {
            return Err(Error::msg("Too many login profiles."));
        }
        if label.is_empty() || label.chars().count() > 40 || !printable(label) {
            return Err(Error::msg("Enter a profile name of up to 40 characters."));
        }
        if m.login_accounts.iter().any(|e| Some(e) != previous.as_ref() && e.label.to_lowercase() == label.to_lowercase()) {
            return Err(Error::msg("That profile name is already in use."));
        }
        if account.is_empty() {
            return Err(Error::msg("Enter a login ID or email."));
        }
        if password.is_empty() {
            let has = previous.as_ref().is_some_and(|p| secrets.get(&p.credential_key).is_ok_and(|s| !s.is_empty()));
            if !has {
                return Err(Error::msg("Enter a password to register these credentials."));
            }
        }
        let mut created = Vec::new();
        let result = (|| -> Result<LoginAccount> {
            let account_key = Self::store_secret(secrets, "account", account)?;
            created.push(account_key.clone());
            let password_key = if password.is_empty() {
                previous.as_ref().unwrap().credential_key.clone()
            } else {
                let key = Self::store_secret(secrets, "password", password)?;
                created.push(key.clone());
                key
            };
            let entry = LoginAccount {
                id: if account_id.is_empty() { new_id() } else { account_id.to_string() },
                label: label.into(),
                account_key,
                credential_key: password_key,
            };
            let mut entries = m.login_accounts.clone();
            match &previous {
                Some(old) => {
                    if let Some(slot) = entries.iter_mut().find(|e| *e == old) {
                        *slot = entry.clone();
                    }
                }
                None => entries.push(entry.clone()),
            }
            self.update_login_accounts(index, entries)?;
            Ok(entry)
        })();
        let entry = match result {
            Ok(entry) => entry,
            Err(error) => {
                self.clear_login_secrets(secrets, &created);
                return Err(error);
            }
        };
        if let Some(old) = previous {
            let stale: Vec<String> = [old.account_key, old.credential_key]
                .into_iter()
                .filter(|k| *k != entry.account_key && *k != entry.credential_key)
                .collect();
            self.clear_login_secrets(secrets, &stale);
        }
        Ok(entry.id)
    }

    pub fn remove_extra_account(&mut self, secrets: &dyn Secrets, macro_id: &str, account_id: &str) -> Result<()> {
        let index = self.index(macro_id)?;
        let entries = self.data.macros[index].login_accounts.clone();
        let Some(previous) = entries.iter().find(|e| e.id == account_id).cloned() else {
            return Err(Error::msg("This login profile is no longer available."));
        };
        self.update_login_accounts(index, entries.into_iter().filter(|e| *e != previous).collect())?;
        self.clear_login_secrets(secrets, &[previous.account_key, previous.credential_key]);
        Ok(())
    }

    fn update_login_accounts(&mut self, index: usize, entries: Vec<LoginAccount>) -> Result<()> {
        let original = self.data.macros[index].clone();
        let mut updated = original.clone();
        updated.login_accounts = entries;
        validate(&updated)?;
        self.data.macros[index] = updated;
        self.save().inspect_err(|_| self.data.macros[index] = original)
    }

    /// Delete secrets that no macro (or trashed macro) references any more.
    pub fn clear_login_secrets(&self, secrets: &dyn Secrets, keys: &[String]) {
        for key in keys {
            let used = self.data.macros.iter().chain(&self.data.trash).any(|m| {
                *key == m.account_key
                    || *key == m.credential_key
                    || m.login_accounts.iter().any(|e| *key == e.account_key || *key == e.credential_key)
            });
            if !used {
                let _ = secrets.delete(key);
            }
        }
    }

    pub fn resolved_profile(&self, secrets: &dyn Secrets, m: &Macro, with_account: bool, account_id: Option<&str>) -> Result<Profile> {
        if let Some(account_id) = account_id.filter(|a| *a != PRIMARY_ACCOUNT) {
            let entry = m.login_accounts.iter().find(|e| e.id == account_id);
            let (true, Some(entry)) = (m.is_login(), entry) else {
                return Err(Error::msg("This login profile is no longer available."));
            };
            let mut base = self.resolved_profile(secrets, m, false, None)?;
            base.user = if with_account { secrets.get(&entry.account_key)? } else { String::new() };
            base.credential_key = entry.credential_key.clone();
            return Ok(base);
        }
        let user = |fallback: &str| -> Result<String> {
            if with_account && !m.account_key.is_empty() { secrets.get(&m.account_key) } else { Ok(fallback.to_string()) }
        };
        if !m.source_profile.is_empty() {
            let Some(source) = self.source_profiles.iter().find(|p| p.name == m.source_profile) else {
                return Err(Error::msg("Original profile is missing. Edit this macro to make it independent."));
            };
            let mut profile = source.clone();
            profile.title_re = m.title_re.clone();
            profile.user = user(&source.user)?;
            if !m.credential_key.is_empty() {
                profile.credential_key = m.credential_key.clone();
            }
            return Ok(profile);
        }
        Ok(Profile {
            name: m.game.clone(),
            title_re: m.title_re.clone(),
            user: user(&m.user)?,
            credential_key: m.credential_key.clone(),
            ref_width: m.ref_width,
            ref_height: m.ref_height,
            steps: m.steps.clone(),
        })
    }

    /// Legacy profiles plus a detection rule for every macro's game and every saved game.
    pub fn detection_profiles(&self, profiles: &[Profile]) -> Vec<Profile> {
        let mut result = profiles.to_vec();
        for m in &self.data.macros {
            if !result.iter().any(|p| p.name == m.game && p.title_re == m.title_re) {
                result.push(Profile::detection(&m.game, &m.title_re, m.ref_width, m.ref_height));
            }
        }
        for game in self.games() {
            if !result.iter().any(|p| p.title_re == game.title_re) {
                result.push(Profile::detection(&game.name, &game.title_re, 1920, 1080));
            }
        }
        result
    }

    /// Export the library, or with `only` the one macro of that id, to share it.
    pub fn export_file(&self, path: &Path, only: Option<&str>) -> Result<()> {
        let same = |a: &Path, b: &Path| {
            std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(x, y)| x == y) || a == b
        };
        if same(path, &self.path) || same(path, &self.path.with_file_name("history.json")) {
            return Err(Error::msg("Choose a separate export file; do not overwrite the active library."));
        }
        let mut macros: Vec<Macro> = self.data.macros.iter().filter(|m| only.is_none_or(|id| m.id == id)).cloned().collect();
        if macros.is_empty() {
            return Err(Error::msg("There are no macros to export."));
        }
        for m in &mut macros {
            if !m.source_profile.is_empty() {
                if let Some(source) = self.source_profiles.iter().find(|p| p.name == m.source_profile) {
                    m.steps = source.steps.clone();
                    m.ref_width = source.ref_width;
                    m.ref_height = source.ref_height;
                    if m.credential_key.is_empty() {
                        m.credential_key = source.credential_key.clone();
                    }
                    m.login_limit = legacy_login_limit(&source.steps);
                    m.source_profile.clear();
                } else {
                    return Err(Error::msg("Original profile is missing. Edit this macro to make it independent."));
                }
            }
            // Export actions and keyring references, never account names.
            m.user.clear();
            m.account_key.clear();
            m.login_accounts.clear();
        }
        let games = self.games().iter().filter(|g| only.is_none() || macros.iter().any(|m| m.game == g.name)).cloned().collect();
        let data = LibraryData { macros, games: Some(games), ..Default::default() };
        atomic_write(path, &serde_json::to_value(&data)?)
    }

    /// Import macros from an export; returns (imported, skipped). A macro already in the library
    /// (same name, game, type and actions) is skipped, so importing a file twice adds nothing.
    pub fn import_file(&mut self, path: &Path) -> Result<(usize, usize)> {
        let text = std::fs::read_to_string(path)?;
        let data = read_library(&serde_json::from_str(text.trim_start_matches('\u{feff}'))?)?;
        let (mut count, mut skipped) = (0, 0);
        let same = |a: &Macro, b: &Macro| a.name == b.name && a.game == b.game && a.title_re == b.title_re && a.kind == b.kind && a.steps == b.steps;
        for mut m in data.macros {
            if self.data.macros.iter().any(|x| same(x, &m)) {
                skipped += 1;
                continue;
            }
            count += 1;
            m.login_accounts.clear();
            m.id = new_id();
            m.auto = false;
            if self.shortcut_conflict(&m).is_some() {
                m.shortcut.clear();
            }
            self.data.macros.push(m);
        }
        for game in data.games.unwrap_or_default() {
            self.remember_game(&game.name, &game.title_re);
        }
        self.update_game_names(&[]);
        self.save()?;
        Ok((count, skipped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Memory(Mutex<HashMap<String, String>>);

    impl Secrets for Memory {
        fn get(&self, key: &str) -> Result<String> {
            self.0.lock().unwrap().get(key).cloned().ok_or_else(|| Error::msg("Save the game credentials in the editor first."))
        }
        fn store(&self, key: &str, value: &str) -> Result<()> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn sample(name: &str, game: &str, title_re: &str) -> Macro {
        let mut m = new_macro("normal").unwrap();
        m.name = name.into();
        m.game = game.into();
        m.title_re = title_re.into();
        m
    }

    fn library() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(dir.path().join("library.json"), Vec::new()).unwrap();
        (dir, library)
    }

    #[test]
    fn random_delay_is_saved_only_when_set() {
        let mut m = sample("A", "G", "(?i)g");
        assert!(!serde_json::to_string(&m).unwrap().contains("jitter"));
        m.jitter = 20;
        let text = serde_json::to_string(&m).unwrap();
        assert!(text.contains("\"jitter\":20"));
        assert_eq!(serde_json::from_str::<Macro>(&text).unwrap().jitter, 20);
        m.jitter = 51;
        assert_eq!(validate(&m).unwrap_err().to_string(), "Random delay must be 0–50%.");
    }

    #[test]
    fn validation_matches_python_messages() {
        let mut m = sample("A", "G", "(?i)g");
        assert!(validate(&m).is_ok());
        m.steps = vec!["click:2000,10".into()];
        assert_eq!(validate(&m).unwrap_err().to_string(), "Click coordinates must fit the reference dimensions.");
        m.steps = vec!["wait:1".into()];
        m.auto = true;
        assert_eq!(validate(&m).unwrap_err().to_string(), "First-F9 auto login requires a login macro with one repeat.");
        m.auto = false;
        m.shortcut = "Mouse4".into();
        assert!(validate(&m).is_ok());
        m.shortcut = "F13".into();
        assert!(validate(&m).is_err());
        m.shortcut.clear();
        assert!(m.opens_window(true) && !m.opens_window(false));
        assert!(serde_json::to_value(&m).unwrap().get("after_run").is_none());
        m.after_run = "hide".into();
        assert!(validate(&m).is_ok() && !m.opens_window(true));
        m.kind = "login".into();
        m.after_run.clear();
        assert!(!m.opens_window(true));
        m.after_run = "show".into();
        assert!(m.opens_window(false));
        m.after_run = "maybe".into();
        assert!(validate(&m).is_err());
        let value = json!({"id": "x", "name": "n", "game": "g", "title_re": "g", "kind": "normal",
            "repeat": true, "ref_width": 1, "ref_height": 1, "repeat_delay": 0, "step_delay": 0, "steps": ["wait:1"]});
        assert_eq!(macro_from_value(&value).unwrap_err().to_string(), "repeat must be an integer.");
    }

    #[test]
    fn version_one_sequences_become_normal() {
        let value = json!({"version": 1, "macros": [{"id": "x", "name": "n", "game": "g", "title_re": "g",
            "kind": "sequence", "repeat": 1, "ref_width": 10, "ref_height": 10, "repeat_delay": 0,
            "step_delay": 0, "steps": ["wait:1"]}]});
        let data = read_library(&value).unwrap();
        assert_eq!(data.macros[0].kind, "normal");
        assert!(data.macros[0].enabled);
        assert_eq!(data.version, 2);
        assert!(read_library(&json!({"version": 3, "macros": []})).is_err());
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let (_dir, mut library) = library();
        let mut m = sample("A", "Game", "(?i)game");
        m.extra.insert("future".into(), json!({"x": 1}));
        library.put(m).unwrap();
        let reopened = Library::open(&library.path, Vec::new()).unwrap();
        assert_eq!(reopened.macros()[0].extra["future"], json!({"x": 1}));
        assert_eq!(reopened.games()[0].name, "Game");
    }

    #[test]
    fn shortcut_conflicts_follow_games() {
        let (_dir, mut library) = library();
        library.reserved_shortcuts.insert("F9".into());
        let mut a = sample("A", "Game", "(?i)game");
        a.shortcut = "F6".into();
        library.put(a).unwrap();
        let mut b = sample("B", "Game", "(?i)game");
        b.shortcut = "F6".into();
        assert_eq!(library.put(b.clone()).unwrap_err().to_string(), "\"A\" already uses F6 for this game.");
        let mut other = sample("C", "Other", "(?i)other");
        other.shortcut = "F6".into();
        assert!(library.put(other).is_ok());
        b.shortcut = "F9".into();
        assert!(library.put(b).unwrap_err().to_string().starts_with("That key is already an app shortcut"));
    }

    #[test]
    fn delete_restore_duplicate() {
        let (_dir, mut library) = library();
        let mut a = sample("A", "Game", "(?i)game");
        a.shortcut = "F6".into();
        let a = library.put(a).unwrap();
        library.delete(&a.id).unwrap();
        assert_eq!(library.trash().len(), 1);
        let mut b = sample("B", "Game", "(?i)game");
        b.shortcut = "F6".into();
        library.put(b).unwrap();
        library.restore(&a.id).unwrap();
        assert_eq!(library.get(&a.id).unwrap().shortcut, "");
        let copy = library.duplicate(&a.id).unwrap();
        assert_eq!(copy.name, "A copy");
        assert_ne!(copy.id, a.id);
    }

    #[test]
    fn one_auto_login_per_game() {
        let (_dir, mut library) = library();
        let mut a = new_macro("login").unwrap();
        a.game = "Game".into();
        a.title_re = "(?i)game".into();
        a.auto = true;
        let a = library.put(a).unwrap();
        let mut b = a.clone();
        b.id = new_id();
        let b = library.put(b).unwrap();
        assert!(!library.get(&a.id).unwrap().auto);
        assert_eq!(library.auto_for("My Game").unwrap().id, b.id);
    }

    #[test]
    fn game_patterns_match_python() {
        assert_eq!(
            Library::game_pattern("GeForce NOW - Honkai: Star Rail"),
            r"^(?:GeForce\s*NOW\s*(?:[-–—:]\s*)?)?Honkai:\ Star\ Rail(?:\s+[-–—]\s+(?:GeForce\s*NOW|Chromium|Google Chrome|Mozilla Firefox))?$"
        );
        assert!(pattern::search(&Library::game_pattern("Honkai: Star Rail"), "Honkai: Star Rail - GeForce NOW"));
    }

    #[test]
    fn extra_login_profiles() {
        let (_dir, mut library) = library();
        let secrets = Memory::default();
        let mut m = new_macro("login").unwrap();
        m.game = "Game".into();
        m.title_re = "(?i)game".into();
        let m = library.put(m).unwrap();
        assert_eq!(
            library.save_extra_account(&secrets, &m.id, "", "Alt", "alt@x", "pw").unwrap_err().to_string(),
            "Save the primary account first."
        );
        library.save_login_credentials(&secrets, &m.id, "me@x", "secret").unwrap();
        let id = library.save_extra_account(&secrets, &m.id, "", "Alt", "alt@x", "pw").unwrap();
        let saved = library.get(&m.id).unwrap().clone();
        assert_eq!(library.login_choices(&saved).len(), 2);
        let profile = library.resolved_profile(&secrets, &saved, true, Some(&id)).unwrap();
        assert_eq!(profile.user, "alt@x");
        library.remove_extra_account(&secrets, &m.id, &id).unwrap();
        assert!(secrets.get(&profile.credential_key).is_err());
    }

    #[test]
    fn export_strips_accounts_and_import_renews_ids() {
        let (dir, mut library) = library();
        let mut m = new_macro("login").unwrap();
        m.game = "Game".into();
        m.title_re = "(?i)game".into();
        m.user = "me".into();
        m.auto = true;
        let m = library.put(m).unwrap();
        let export = dir.path().join("export.json");
        library.export_file(&export, None).unwrap();
        assert!(library.export_file(&library.path.clone(), None).is_err());
        assert_eq!(library.import_file(&export).unwrap(), (0, 1), "already in the library");
        let (_other, mut fresh) = super::tests::library();
        assert_eq!(fresh.import_file(&export).unwrap(), (1, 0));
        let imported = &fresh.macros()[0];
        assert_ne!(imported.id, m.id);
        assert_eq!(imported.user, "");
        assert!(!imported.auto);
    }

    #[test]
    fn exports_one_macro_with_its_game() {
        let (dir, mut library) = library();
        let a = library.put(sample("A", "Game A", "(?i)a")).unwrap();
        library.put(sample("B", "Game B", "(?i)b")).unwrap();
        library.remember_game("Game A", "(?i)a");
        library.remember_game("Game B", "(?i)b");
        let export = dir.path().join("one.json");
        library.export_file(&export, Some(&a.id)).unwrap();
        let data: Value = serde_json::from_str(&std::fs::read_to_string(&export).unwrap()).unwrap();
        assert_eq!(data["macros"].as_array().unwrap().len(), 1);
        assert_eq!(data["macros"][0]["name"], "A");
        assert!(data["games"].as_array().unwrap().iter().all(|g| g["name"] == "Game A"));
        assert!(library.export_file(&export, Some("missing")).is_err());
    }

    #[test]
    fn reads_the_installed_library_when_present() {
        // Compatibility check against the real file on a developer machine; read only.
        let Some(appdata) = std::env::var_os("APPDATA") else { return };
        let path = PathBuf::from(appdata).join("MacroStudioNative").join("library.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let value: Value = serde_json::from_str(&text).unwrap();
        let data = read_library(&value).unwrap();
        assert_eq!(data.macros.len(), value["macros"].as_array().unwrap().len());
        // Serializing again keeps every field the Python app wrote.
        let again = serde_json::to_value(&data).unwrap();
        for (original, written) in value["macros"].as_array().unwrap().iter().zip(again["macros"].as_array().unwrap()) {
            for (key, field) in original.as_object().unwrap() {
                assert_eq!(&written[key], field, "field {key}");
            }
        }
    }
}
