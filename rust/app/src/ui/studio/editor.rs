//! The macro editor: Settings and Actions tabs, the typed action inputs, the game chooser, recording setup and Save.

use eframe::egui::{self, RichText};
use egui::class::HasClasses as _;
use gfn_core::library::{Library, Macro, validate};
use gfn_core::pattern;
use gfn_core::settings::{shortcut_error, shortcut_label};
use gfn_core::steps::{BUTTONS, parse_step};
use gfn_windows::credentials::CredentialStore;

use super::super::{
    ACCENT, DANGER, MUTED, PRIMARY, Page, SELECTED, TEXT, Typed, check, combo, expander, field_label, font, help, icon,
    REFERENCE_INFO, icon_button, labeled, muted, rule, section, spin, text_tabs, typed_key,
};
use super::{State, default_name};
use crate::controller::Command;
use crate::model::{CaptureOwner, RecordRequest, RecordResult};

/// The action types of the New action combo, as macro_inputs.ACTIONS.
const ACTIONS: [(&str, &str); 15] = [
    ("wait", "Wait"),
    ("click", "Click position"),
    ("key", "Press key / shortcut"),
    ("down", "Hold key"),
    ("up", "Release key"),
    ("move", "Move pointer"),
    ("button", "Mouse button"),
    ("wheel", "Scroll"),
    ("text", "Type text"),
    ("clear", "Clear field"),
    ("tab", "Tab"),
    ("enter", "Enter"),
    ("shifttab", "Shift+Tab"),
    ("id", "Enter saved account"),
    ("pw", "Enter saved password"),
];

const MODIFIERS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Super"];

/// The editor's two tabs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Settings,
    Actions,
}

/// The typed fields of one action (macro_inputs.ActionInputs). Numbers stay text, as in the
/// GTK spin buttons, so a bad entry is reported instead of silently replaced.
struct Inputs {
    action: &'static str,
    delay: String,
    x: String,
    y: String,
    wheel_x: String,
    wheel_y: String,
    button: usize,
    press: bool,
    key: String,
    modifiers: [bool; 4],
    text: String,
    loaded: String,
    dirty: bool,
}

/// The key names of the key combo: common keys first, then every other known key.
fn key_options() -> &'static [(String, String)] {
    static OPTIONS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| {
        let definitions = gfn_core::keys::definitions();
        let mut names: Vec<String> =
            ["ENTER", "ESC", "SPACE", "TAB", "BACKSPACE", "DELETE", "UP", "DOWN", "LEFT", "RIGHT", "HOME", "END", "PAGEUP", "PAGEDOWN"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        names.extend(('A'..='Z').chain('0'..='9').map(String::from));
        names.extend((1..=24).map(|i| format!("F{i}")));
        let mut sorted: Vec<&String> = definitions.keys().collect();
        sorted.sort();
        names.extend(sorted.into_iter().cloned());
        let mut seen = std::collections::HashSet::new();
        names
            .into_iter()
            .filter(|name| definitions.contains_key(name) && name != "MAX" && seen.insert(name.clone()))
            .map(|name| {
                let title = match name.as_str() {
                    "ESC" => "Escape".to_string(),
                    "UP" => "Arrow up".to_string(),
                    "DOWN" => "Arrow down".to_string(),
                    "LEFT" => "Arrow left".to_string(),
                    "RIGHT" => "Arrow right".to_string(),
                    "PAGEUP" => "Page up".to_string(),
                    "PAGEDOWN" => "Page down".to_string(),
                    _ if name.chars().count() == 1 || (name.starts_with('F') && name[1..].chars().all(|c| c.is_ascii_digit()) && name.len() > 1) => {
                        name.clone()
                    }
                    _ => python_title(&name.replace('_', " ")),
                };
                (name, title)
            })
            .collect()
    })
}

/// Python's str.title(): a letter after a non-letter starts upper case, others lower.
fn python_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous_letter = false;
    for c in text.chars() {
        if c.is_alphabetic() {
            if previous_letter {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            previous_letter = true;
        } else {
            out.push(c);
            previous_letter = false;
        }
    }
    out
}

impl Inputs {
    fn new() -> Self {
        let mut inputs = Inputs {
            action: "wait",
            delay: "500".into(),
            x: "0".into(),
            y: "0".into(),
            wheel_x: "0".into(),
            wheel_y: "1".into(),
            button: 0,
            press: true,
            key: String::new(),
            modifiers: [false; 4],
            text: String::new(),
            loaded: String::new(),
            dirty: false,
        };
        inputs.load("wait:500");
        inputs
    }

    /// Show a stored action in the fields.
    fn load(&mut self, step: &str) {
        let (kind, value) = step.split_once(':').unwrap_or((step, ""));
        if let Some((id, _)) = ACTIONS.iter().find(|(id, _)| *id == kind) {
            self.action = id;
        }
        if let Ok(action) = parse_step(step) {
            use gfn_core::steps::Action;
            match action {
                Action::Wait(ms) => self.delay = ms.to_string(),
                Action::Click(x, y) | Action::Move(x, y) => {
                    self.x = x.to_string();
                    self.y = y.to_string();
                }
                Action::Text(text) => self.text = text,
                Action::Wheel(x, y) => {
                    self.wheel_x = x.to_string();
                    self.wheel_y = y.to_string();
                }
                Action::Button(index, pressed) => {
                    self.button = index as usize;
                    self.press = pressed;
                }
                Action::Key(_) | Action::Down(_) | Action::Up(_) => self.load_key(value),
                _ => {}
            }
        }
        self.loaded = step.to_string();
        self.dirty = false;
    }

    fn load_key(&mut self, value: &str) {
        let alias = |part: &str| match part.trim().to_uppercase().as_str() {
            "CTRL" | "CONTROL" | "LEFTCTRL" => Some(0),
            "ALT" | "LEFTALT" => Some(1),
            "SHIFT" | "LEFTSHIFT" => Some(2),
            "SUPER" | "WIN" | "LEFTMETA" => Some(3),
            _ => None,
        };
        let cleaned = value.replace(['{', '}'], "");
        let parts: Vec<&str> = cleaned.split('+').collect();
        let mut keys: Vec<&str> = parts.iter().copied().filter(|p| alias(p).is_none()).map(str::trim).collect();
        let mut modifier_parts: &[&str] = &parts;
        if keys.is_empty() {
            // A modifier can also be the sole pressed key.
            keys = vec![parts.last().map(|p| p.trim()).unwrap_or_default()];
            modifier_parts = &parts[..parts.len().saturating_sub(1)];
        }
        self.modifiers = [false; 4];
        for part in modifier_parts {
            if let Some(index) = alias(part) {
                self.modifiers[index] = true;
            }
        }
        let keys = keys.join("+");
        let identity = match keys.to_uppercase().as_str() {
            "ESCAPE" => "ESC".to_string(),
            "RETURN" => "ENTER".to_string(),
            "DEL" => "DELETE".to_string(),
            "CTRL" | "CONTROL" => "LEFTCTRL".to_string(),
            "ALT" => "LEFTALT".to_string(),
            "SHIFT" => "LEFTSHIFT".to_string(),
            "SUPER" | "WIN" => "LEFTMETA".to_string(),
            upper => upper.to_string(),
        };
        self.key = key_options().iter().find(|(name, _)| *name == identity).map(|(_, title)| title.clone()).unwrap_or(keys);
    }

    /// The stored step for the fields (ActionInputs.value).
    fn value(&self) -> Result<String, String> {
        if !self.dirty {
            return Ok(self.loaded.clone());
        }
        let number = |text: &str| text.trim().parse::<i64>().map_err(|_| "Enter whole numbers in the numeric fields.".to_string());
        let action = self.action;
        let step = match action {
            "wait" => format!("wait:{}", number(&self.delay)?),
            "click" | "move" => {
                let (x, y) = (number(&self.x)?, number(&self.y)?);
                if x > 10_000 || y > 10_000 {
                    return Err("Coordinates must be between 0 and 10000.".into());
                }
                format!("{action}:{x},{y}")
            }
            "wheel" => format!("wheel:{},{}", number(&self.wheel_x)?, number(&self.wheel_y)?),
            "button" => format!("button:{},{}", BUTTONS[self.button.min(BUTTONS.len() - 1)], u8::from(self.press)),
            "key" | "down" | "up" => {
                let text = self.key.trim();
                let key = key_options()
                    .iter()
                    .find(|(name, title)| title.to_lowercase() == text.to_lowercase() || *name == text)
                    .map(|(name, _)| name.clone())
                    .unwrap_or_else(|| text.to_string());
                if key.is_empty() {
                    return Err("Choose a key from the list.".into());
                }
                let mut parts: Vec<String> = Vec::new();
                if action == "key" {
                    parts.extend(MODIFIERS.iter().zip(self.modifiers).filter(|(_, on)| *on).map(|(name, _)| name.to_string()));
                }
                parts.push(key);
                format!("{action}:{}", parts.join("+"))
            }
            "text" => format!("text:{}", self.text),
            other => other.to_string(),
        };
        parse_step(&step).map_err(|e| e.to_string())?;
        Ok(step)
    }
}

/// The game chooser (macro_inputs.GameInputs): a known rule, or a custom literal title or regex.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    None,
    Option(usize),
    Custom,
}

struct GameInputs {
    /// (label, game, pattern), duplicates of a name numbered "· rule N".
    options: Vec<(String, String, String)>,
    choice: Choice,
    contains_mode: bool,
    contains: String,
}

impl GameInputs {
    fn new(pairs: Vec<(String, String)>, game: &str, title_re: &str) -> Self {
        let mut options: Vec<(String, String, String)> = Vec::new();
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for (name, pattern_text) in pairs {
            if name.is_empty() || pattern_text.is_empty() || options.iter().any(|(_, n, p)| *n == name && *p == pattern_text) {
                continue;
            }
            let count = counts.entry(name.clone()).or_insert(0);
            *count += 1;
            let label = if *count == 1 { name.clone() } else { format!("{name} · rule {count}") };
            options.push((label, name, pattern_text));
        }
        let current = options.iter().position(|(_, n, p)| n == game && p == title_re);
        let choice = match current {
            Some(index) => Choice::Option(index),
            None if !game.is_empty() || !title_re.is_empty() => Choice::Custom,
            None => Choice::None,
        };
        GameInputs { options, choice, contains_mode: title_re.is_empty(), contains: String::new() }
    }
}

/// Python's re.escape: a backslash before each regex metacharacter and whitespace.
fn regex_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The numeric settings, kept as typed (GTK spin buttons).
#[derive(Clone, PartialEq)]
struct Numbers {
    repeat: String,
    repeat_delay: String,
    step_delay: String,
    jitter: String,
    ref_width: String,
    ref_height: String,
    login_limit: String,
}

/// Everything Save would write, to tell an edited draft from an untouched one.
#[derive(Clone, PartialEq)]
struct Form {
    m: Macro,
    steps: Vec<String>,
    numbers: Numbers,
    account: String,
    password: String,
}

pub(super) struct Draft {
    pub m: Macro,
    pub is_new: bool,
    pub steps: Vec<String>,
    pub account: String,
    pub loaded_account: String,
    pub password: String,
    /// Waiting for a shortcut key.
    pub capturing: bool,
    /// The recording page replaces the action list while it is open.
    pub recording: bool,
    pub record_keyboard: bool,
    pub record_mouse: bool,
    pub record_replace: bool,
    /// The actions, action delay and login limit from before the last recording.
    record_undo: Option<(Vec<String>, String, String)>,
    section: Section,
    selected: Option<usize>,
    /// The selection the list last scrolled to.
    shown: Option<usize>,
    inputs: Inputs,
    action_error: Option<String>,
    numbers: Numbers,
    game: GameInputs,
    credentials_open: bool,
    advanced_open: bool,
    shortcut_status: String,
    /// The original account, to tell whether it changed.
    original_user: String,
    /// The fields as they were opened.
    clean: Option<Form>,
    /// The edits that "go back again to discard" was said about; a later edit asks again.
    discard: Option<Form>,
}

impl Draft {
    pub fn new(m: Macro, is_new: bool, account: String, games: Vec<(String, String)>) -> Self {
        let numbers = Numbers {
            repeat: m.repeat.to_string(),
            repeat_delay: m.repeat_delay.to_string(),
            step_delay: m.step_delay.to_string(),
            jitter: m.jitter.to_string(),
            ref_width: m.ref_width.to_string(),
            ref_height: m.ref_height.to_string(),
            login_limit: m.login_limit.to_string(),
        };
        let defaults = [(m.login_limit, 0), (m.repeat_delay, 0), (m.step_delay, 120), (m.jitter, 0), (m.ref_width, 1920), (m.ref_height, 1080)];
        let advanced_open = defaults.iter().any(|(value, default)| value != default);
        let mut draft = Draft {
            game: GameInputs::new(games, &m.game, &m.title_re),
            steps: m.steps.clone(),
            section: if m.game.is_empty() { Section::Settings } else { Section::Actions },
            credentials_open: m.is_login(),
            original_user: account.clone(),
            loaded_account: account.clone(),
            account,
            m,
            is_new,
            password: String::new(),
            capturing: false,
            recording: false,
            record_keyboard: true,
            record_mouse: true,
            record_replace: true,
            record_undo: None,
            selected: None,
            shown: None,
            inputs: Inputs::new(),
            action_error: None,
            numbers,
            advanced_open,
            shortcut_status: String::new(),
            clean: None,
            discard: None,
        };
        draft.clean = Some(draft.form());
        draft
    }

    fn form(&self) -> Form {
        Form {
            m: self.m.clone(),
            steps: self.steps.clone(),
            numbers: self.numbers.clone(),
            account: self.account.clone(),
            password: self.password.clone(),
        }
    }

    pub(super) fn unsaved(&self) -> bool {
        self.clean.as_ref() != Some(&self.form())
    }

    /// True when the editor may be left. With unsaved edits the first attempt only warns.
    fn confirm_leave(&mut self) -> bool {
        let form = self.form();
        if self.clean.as_ref() == Some(&form) || self.discard.as_ref() == Some(&form) {
            return true;
        }
        self.discard = Some(form);
        false
    }

    /// The settings page with the account fields open, as after managing accounts.
    pub(super) fn show_credentials(&mut self) {
        self.section = Section::Settings;
        self.credentials_open = true;
    }

    fn reference(&self) -> Result<(i64, i64), String> {
        let parse = |text: &str| text.trim().parse::<i64>();
        let (Ok(width), Ok(height)) = (parse(&self.numbers.ref_width), parse(&self.numbers.ref_height)) else {
            return Err("Enter whole numbers for the reference resolution in Settings.".into());
        };
        if !(1..=10_000).contains(&width) || !(1..=10_000).contains(&height) {
            return Err("Reference dimensions must be between 1 and 10000 in Settings.".into());
        }
        Ok((width, height))
    }

    /// The fields' step, checked against the reference size (action_value).
    fn action_value(&self) -> Result<String, String> {
        let (width, height) = self.reference()?;
        let step = self.inputs.value()?;
        if let Ok(gfn_core::steps::Action::Click(x, y) | gfn_core::steps::Action::Move(x, y)) = parse_step(&step)
            && (x > width || y > height)
        {
            return Err("Click coordinates must fit the reference resolution in Settings.".into());
        }
        Ok(step)
    }

    /// Re-validate after a field change; an edited step follows the fields at once.
    fn action_changed(&mut self) {
        match self.action_value() {
            Ok(step) => {
                self.action_error = None;
                if let Some(index) = self.selected
                    && let Some(slot) = self.steps.get_mut(index)
                {
                    *slot = step;
                }
            }
            Err(error) => self.action_error = Some(error),
        }
    }

    fn select(&mut self, index: Option<usize>) {
        if self.action_error.is_some() && self.selected.is_some() {
            return; // Fix the edited action first.
        }
        self.selected = index.filter(|i| *i < self.steps.len());
        let step = self.selected.map(|i| self.steps[i].clone()).unwrap_or_else(|| "wait:500".into());
        self.inputs.load(&step);
        self.action_error = self.action_value().err();
    }

    fn valid(&self) -> bool {
        self.action_error.is_none()
    }

    fn has_credentials(&self) -> bool {
        self.steps.iter().any(|s| s == "id" || s == "pw")
    }
}

/// How a step reads in the list ("01  Wait  500 ms").
fn step_parts(page: &Page, raw: &str) -> (String, String) {
    let (action, value) = raw.split_once(':').unwrap_or((raw, ""));
    let name = match action {
        "wait" => "Wait",
        "click" => "Click",
        "key" => "Press",
        "text" => "Type",
        "down" => "Hold key",
        "up" => "Release key",
        "move" => "Move pointer",
        "button" => "Mouse button",
        "wheel" => "Scroll",
        "id" => "Enter account",
        "pw" => "Enter password",
        "clear" => "Clear field",
        "tab" => "Tab",
        "enter" => "Enter",
        "shifttab" => "Shift+Tab",
        other => other,
    };
    let value = match action {
        "wait" => format!("{value} ms"),
        "button" => {
            let (button, state) = value.split_once(',').unwrap_or((value, ""));
            format!("{} · {}", page.tr(button), page.tr(if state == "1" { "Press" } else { "Release" }))
        }
        "wheel" => {
            let mut parts = value.split(',').map(|v| v.trim().parse::<i64>().unwrap_or(0));
            let (x, y) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
            [(if x > 0 { "Right" } else { "Left" }, x), (if y > 0 { "Up" } else { "Down" }, y)]
                .iter()
                .filter(|(_, amount)| *amount != 0)
                .map(|(title, amount)| format!("{} {}", page.tr(title), amount.abs()))
                .collect::<Vec<_>>()
                .join(", ")
        }
        "text" => {
            let text = value.replace('\r', "").replace('\n', " ↵ ");
            if text.chars().count() > 120 { format!("{}…", text.chars().take(117).collect::<String>()) } else { text }
        }
        _ => value.to_string(),
    };
    (page.tr(name), value)
}

impl State {
    pub(super) fn editor(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let Some(mut draft) = self.draft.take() else { return };
        if let Some(result) = page.m.record_result.take() {
            self.accept_recording(page, &mut draft, result);
        }
        if let Some(notice) = page.m.record_notice.take() {
            draft.recording = true;
            draft.section = Section::Actions;
            self.say(notice, true);
        }
        if let Some((x, y)) = page.m.captured_point.take() {
            draft.steps.push(format!("click:{x},{y}"));
            draft.section = Section::Actions;
            self.say(format!("Captured click position {x},{y}. Save the macro to keep it."), false);
        }
        let mut keep = true;
        let back = std::mem::take(&mut self.back);
        if back && draft.recording {
            self.record_back(page, &mut draft);
        } else if back || (!draft.capturing && !draft.recording && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
            keep = !draft.confirm_leave();
            if keep {
                self.say("Unsaved changes. Save, or go back again to discard them.", true);
            } else {
                self.status.clear();
            }
        }
        ui.label(RichText::new(page.tr(if draft.is_new { "New macro" } else { "Edit macro" })).font(font(14.0, 600)).color(TEXT));
        let mut index = if draft.section == Section::Settings { 0 } else { 1 };
        let before = index;
        text_tabs(ui, &[page.tr("Settings"), page.tr("Actions")], &mut index);
        if index != before {
            draft.section = if index == 0 { Section::Settings } else { Section::Actions };
            if draft.section == Section::Settings && draft.recording {
                self.record_back(page, &mut draft);
            }
        }
        ui.add_space(2.0);
        let footer = if draft.recording { 9.0 } else { 37.0 };
        let size = egui::vec2(ui.available_width(), (ui.available_height() - footer - 8.0).max(60.0));
        let mut save = ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S));
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            match draft.section {
                Section::Settings => self.settings_tab(ui, page, &mut draft),
                Section::Actions if draft.recording => self.record_page(ui, page, &mut draft),
                Section::Actions => self.actions_tab(ui, page, &mut draft),
            }
        });
        // Footer (.context-bar): Save macro on the right.
        ui.spacing_mut().item_spacing.y = 0.0;
        rule(ui);
        ui.add_space(8.0);
        if !draft.recording {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = labeled(ui.ctx(), "document-save", page.tr("Save macro")).with_class(PRIMARY);
                if ui.add_enabled(draft.valid(), button).on_hover_text(page.tr("Save macro · Ctrl+S")).clicked() {
                    save = true;
                }
            });
        }
        if save && !draft.recording {
            if let Some(error) = &draft.action_error {
                self.say(error.clone(), true);
            } else {
                match save_draft(page, &mut draft) {
                    Ok(()) => {
                        self.say("Macro saved. Hide removes it from the picker and first-F9 auto login.", false);
                        page.cmd(Command::LibraryChanged);
                        keep = false;
                    }
                    Err(error) => self.say(error, true),
                }
            }
        }
        if keep {
            self.draft = Some(draft);
        } else {
            if draft.capturing {
                page.cmd(Command::Capture(None));
            }
            if page.m.armed() {
                page.cmd(Command::CancelRecording);
            }
            page.cmd(Command::AcknowledgeRecording);
        }
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft) {
        super::super::scroll(ui, egui::ScrollArea::vertical().auto_shrink([false, false]), |ui| {
            let width = ui.available_width();
            ui.spacing_mut().item_spacing.y = 12.0;
            section(ui, page.tr("Identity"));
            labeled_entry(ui, &page.tr("Name"), &mut draft.m.name);
            field_label(ui, page.tr("Macro type"));
            let kind_title = if draft.m.is_login() { "Login Macro" } else { "Normal Macro" };
            let mut kind = draft.m.kind.clone();
            combo("macro-type", page.tr(kind_title), width).show_ui(ui, |ui| {
                for (value, title) in [("login", "Login Macro"), ("normal", "Normal Macro")] {
                    ui.selectable_value(&mut kind, value.to_string(), page.tr(title));
                }
            })
            .response
            .on_hover_text(page.tr("Login macros can run on the first F9. Normal macros run manually. Changing type preserves actions."));
            if kind != draft.m.kind {
                draft.m.kind = kind;
                if !draft.m.is_login() {
                    draft.m.auto = false;
                }
            }
            self.game_inputs(ui, page, draft, width);
            labeled_entry(ui, &page.tr("Description"), &mut draft.m.description);
            if draft.m.is_login() || draft.has_credentials() {
                ui.spacing_mut().item_spacing.y = 0.0;
                expander(ui, &mut draft.credentials_open, &page.tr("Account and password"));
                if draft.credentials_open {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    labeled_entry(ui, &page.tr("Account / email"), &mut draft.account);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        field_label(ui, page.tr("New password (optional)"))
                            .on_hover_text(page.tr("Saved only in Windows Credential Manager on this PC"));
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.password)
                                .password(true)
                                .hint_text(page.tr("Leave blank to keep saved password"))
                                .desired_width(f32::INFINITY),
                        )
                        .on_hover_text(page.tr("Saved only in Windows Credential Manager. Leave blank to keep the saved password."));
                    });
                    let can = !draft.is_new && draft.m.is_login();
                    if ui
                        .add_enabled(can, egui::Button::new(page.tr("Manage login accounts")))
                        .on_hover_text(page.tr("Add a second account for this login or change a saved one."))
                        .clicked()
                    {
                        if draft.unsaved() {
                            self.say("Save or discard your changes before managing accounts.", true);
                        } else {
                            self.status.clear();
                            self.accounts = Some(super::accounts::Accounts::open(page, &draft.m));
                        }
                    }
                }
                ui.spacing_mut().item_spacing.y = 12.0;
            }
            ui.add_space(12.0);
            section(ui, page.tr("Playback"));
            if draft.m.is_login() {
                check(ui, &mut draft.m.auto, page.tr("Run this login on the first F9 for its game"));
            }
            check(ui, &mut draft.m.enabled, page.tr("Enabled"));
            self.shortcut(ui, page, draft);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                field_label(ui, page.tr("Window after it runs"));
                let title = |value: &str| gfn_core::library::AFTER_RUN.iter().find(|(v, _)| *v == value).map(|(_, t)| page.tr(t)).unwrap_or_default();
                combo("after-run", title(&draft.m.after_run), width).show_ui(ui, |ui| {
                    for (value, _) in gfn_core::library::AFTER_RUN {
                        ui.selectable_value(&mut draft.m.after_run, value.to_string(), title(value));
                    }
                });
                muted(ui, page.tr("If the macro fails, the window always opens to show why."));
            });
            if draft.m.kind == "normal" {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    field_label(ui, page.tr("Daily run time"));
                    let entry = egui::TextEdit::singleline(&mut draft.m.schedule).hint_text(page.tr("Such as 07:30. Blank is off.")).desired_width(width);
                    ui.add(entry);
                    let help = page.tr("Runs once a day at this time if the game is open in GFN and you are not using the mouse or keyboard. It waits up to 10 minutes for that.");
                    ui.add(egui::Label::new(RichText::new(help).color(MUTED).size(11.0)).wrap());
                });
            }
            let half = (width - 12.0) / 2.0;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                field_label(ui, page.tr("Repeats")).on_hover_text(page.tr("Repeat count"));
                spin(ui, &mut draft.numbers.repeat, 1..=100, half);
            });
            ui.spacing_mut().item_spacing.y = 0.0;
            expander(ui, &mut draft.advanced_open, &page.tr("Advanced settings"));
            if draft.advanced_open {
                ui.add_space(8.0);
                let mut fields: Vec<(&str, &str, &mut String, std::ops::RangeInclusive<i64>)> = Vec::new();
                let numbers = &mut draft.numbers;
                if draft.m.kind == "login" {
                    fields.push(("Login action limit", "How many actions, from the first one, the login runs. 0 runs them all. Full login in the F9 popup always runs them all.", &mut numbers.login_limit, 0..=1000));
                }
                fields.push(("Repeat delay · ms (1000 = 1 s)", "", &mut numbers.repeat_delay, 0..=600_000));
                fields.push(("Action delay · ms (1000 = 1 s)", "", &mut numbers.step_delay, 0..=10_000));
                fields.push(("Reference width", REFERENCE_INFO, &mut numbers.ref_width, 1..=10_000));
                fields.push(("Reference height", REFERENCE_INFO, &mut numbers.ref_height, 1..=10_000));
                fields.push(("Random delay · %", "Makes each wait and delay randomly longer or shorter by up to this much. At 20%, a 1000 ms wait takes 800 to 1200 ms. 0 is off.", &mut numbers.jitter, 0..=50));
                let mut changed = false;
                let mut iter = fields.into_iter().peekable();
                while iter.peek().is_some() {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for _ in 0..2 {
                            let Some((title, tip, value, range)) = iter.next() else { break };
                            ui.vertical(|ui| {
                                ui.set_width(half);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.horizontal(|ui| {
                                    ui.set_height(24.0);
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    ui.add(egui::Label::new(RichText::new(page.tr(title)).color(MUTED).size(11.0)));
                                    if !tip.is_empty() {
                                        help(ui, &page.tr(tip));
                                    }
                                });
                                changed |= spin(ui, value, range, half);
                            });
                        }
                    });
                    ui.add_space(10.0);
                }
                if changed {
                    // The reference size bounds click positions.
                    draft.action_error = draft.action_value().err();
                    if let Some(error) = &draft.action_error {
                        self.say(error.clone(), true);
                    }
                }
            }
        });
    }

    fn game_inputs(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft, width: f32) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            field_label(ui, page.tr("Game"));
            let game = &mut draft.game;
            let selected = match game.choice {
                Choice::None => page.tr("Choose a game…"),
                Choice::Option(index) => game.options[index].0.clone(),
                Choice::Custom => page.tr("Custom game…"),
            };
            let mut choice = game.choice;
            let response = combo("game-choice", selected, width).show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, Choice::None, page.tr("Choose a game…"));
                for (index, (label, _, _)) in game.options.iter().enumerate() {
                    ui.selectable_value(&mut choice, Choice::Option(index), label);
                }
                ui.selectable_value(&mut choice, Choice::Custom, page.tr("Custom game…"));
            });
            if matches!(choice, Choice::Option(_)) {
                response.response.on_hover_text(page.tr("Game detection uses the saved window-title rule."));
            }
            if choice != game.choice {
                game.choice = choice;
                match choice {
                    Choice::Option(index) => {
                        draft.m.game = game.options[index].1.clone();
                        draft.m.title_re = game.options[index].2.clone();
                    }
                    Choice::Custom => {
                        if game.contains_mode {
                            draft.m.title_re = regex_escape(&game.contains);
                        }
                    }
                    Choice::None => {
                        draft.m.game.clear();
                        draft.m.title_re.clear();
                    }
                }
            }
            if game.choice != Choice::Custom {
                return;
            }
            labeled_entry(ui, &page.tr("Game name"), &mut draft.m.game);
            let title = if game.contains_mode { "Window title contains" } else { "Advanced title pattern" };
            let mut contains_mode = game.contains_mode;
            combo("game-match", page.tr(title), width).show_ui(ui, |ui| {
                ui.selectable_value(&mut contains_mode, true, page.tr("Window title contains"));
                ui.selectable_value(&mut contains_mode, false, page.tr("Advanced title pattern"));
            });
            if contains_mode != game.contains_mode {
                game.contains_mode = contains_mode;
                if contains_mode {
                    draft.m.title_re = regex_escape(&game.contains);
                }
            }
            if game.contains_mode {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    field_label(ui, page.tr("Title text"));
                    let entry = egui::TextEdit::singleline(&mut game.contains)
                        .hint_text(page.tr("Text shown in the game window title"))
                        .desired_width(f32::INFINITY);
                    if ui.add(entry).changed() {
                        draft.m.title_re = regex_escape(&game.contains);
                    }
                });
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    field_label(ui, page.tr("Window title pattern (regex)"));
                    ui.add(egui::TextEdit::singleline(&mut draft.m.title_re).desired_width(f32::INFINITY))
                        .on_hover_text(page.tr("Advanced: a case-insensitive regular expression. Existing rules are preserved."));
                });
            }
        });
    }

    fn actions_tab(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft) {
        let width = ui.available_width();
        // Header: Action sequence, Discard recording, Record actions, Recording options.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            section(ui, page.tr("Action sequence"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, "open-menu", &page.tr("Recording options"), true).clicked() {
                    draft.recording = true;
                    self.status.clear();
                }
                if ui.add(labeled(ui.ctx(), "media-record", page.tr("Record actions"))).clicked() {
                    self.quick_record(page, draft);
                }
                if draft.record_undo.is_some()
                    && icon_button(ui, "edit-undo", &page.tr("Discard recording and restore the actions from before it"), true).clicked()
                {
                    discard_recording(self, draft);
                }
            });
        });
        // The inspector below the list: New action, the typed fields, the step tools.
        let inspector = self.inspector_height(draft);
        let list_height = (ui.available_height() - inspector - 8.0).max(33.0);
        super::super::scroll(ui, egui::ScrollArea::vertical().id_salt("steps").max_height(list_height).auto_shrink([false, false]), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut clicked = None;
            for (index, raw) in draft.steps.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 33.0), egui::Sense::click());
                if draft.selected == Some(index) {
                    ui.painter().rect_filled(rect, 0, SELECTED);
                    if draft.shown != draft.selected {
                        // An added, moved or recorded action may be outside the view.
                        ui.scroll_to_rect(rect, None);
                    }
                }
                if response.has_focus() {
                    ui.painter().rect_stroke(rect, 0, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
                }
                let (name, value) = step_parts(page, raw);
                let mut job = egui::text::LayoutJob::default();
                let format = |w: u16, color| egui::TextFormat { font_id: font(13.0, w), color, ..Default::default() };
                job.append(&format!("{:02}", index + 1), 0.0, format(400, MUTED));
                job.append(&format!("  {name}"), 0.0, format(700, TEXT));
                job.append(&format!("  {value}"), 0.0, format(400, MUTED));
                job.wrap = egui::text::TextWrapping { max_width: rect.width() - 20.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), galley, TEXT);
                if response.on_hover_text(raw).clicked() {
                    clicked = Some(index);
                }
            }
            draft.shown = draft.selected;
            if let Some(index) = clicked {
                draft.select(Some(index));
            }
        });
        // New action / Edit action N.
        ui.horizontal(|ui| {
            let title = match draft.selected {
                Some(index) => gfn_core::i18n::format(&page.tr("Edit action {number}"), &[("number", &(index + 1).to_string())]),
                None => page.tr("New action"),
            };
            let tip = if draft.selected.is_some() {
                "Changes update this draft action. Save the macro to keep them."
            } else {
                "Choose an action and use + to append it."
            };
            ui.add(egui::Label::new(RichText::new(title).font(font(12.0, 600)).color(MUTED))).on_hover_text(page.tr(tip));
            if draft.selected.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, "edit-clear", &page.tr("Clear selection to start a new action"), true).clicked() {
                        draft.action_error = None;
                        draft.selected = None;
                        draft.select(None);
                    }
                });
            }
        });
        if self.action_inputs(ui, page, draft, width) {
            draft.inputs.dirty = true;
            draft.action_changed();
        }
        if let Some(error) = &draft.action_error {
            ui.label(RichText::new(page.tr(error)).color(DANGER).size(11.0));
        }
        // Step tools.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let valid = draft.valid();
            let add = labeled(ui.ctx(), "list-add", page.tr("Add action"));
            if ui.add_enabled(valid, add).on_hover_text(page.tr("Append a new action using the values above")).clicked()
                && let Ok(step) = draft.action_value()
            {
                draft.steps.push(step);
                draft.selected = Some(draft.steps.len() - 1);
            }
            if icon_button(ui, "find-location", &page.tr("Capture click position"), true).clicked() {
                match capture_request(draft) {
                    Ok(request) => {
                        self.status.clear();
                        page.cmd(Command::CapturePoint(request));
                    }
                    Err(error) => self.say(error, true),
                }
            }
            if let Some(index) = draft.selected {
                let count = draft.steps.len();
                if icon_button(ui, "go-up", &page.tr("Move up"), index > 0 && valid).clicked() {
                    draft.steps.swap(index, index - 1);
                    draft.selected = Some(index - 1);
                }
                if icon_button(ui, "go-down", &page.tr("Move down"), index + 1 < count && valid).clicked() {
                    draft.steps.swap(index, index + 1);
                    draft.selected = Some(index + 1);
                }
                if icon_button(ui, "list-remove", &page.tr("Remove action"), true).clicked() {
                    draft.steps.remove(index);
                    draft.action_error = None;
                    draft.selected = None;
                    draft.select(None);
                }
            }
        });
    }

    /// Roughly how tall the inspector is for the current action type.
    fn inspector_height(&self, draft: &Draft) -> f32 {
        let values = match draft.inputs.action {
            "wait" | "wheel" => 42.0,
            "click" | "move" => 66.0,
            "key" => if draft.inputs.action == "key" { 32.0 + 6.0 + 22.0 } else { 32.0 },
            "down" | "up" | "button" => 32.0,
            "text" => 76.0,
            _ => 16.0,
        };
        let error = if draft.action_error.is_some() { 21.0 } else { 0.0 };
        28.0 + 8.0 + 30.0 + 8.0 + values + error + 8.0 + 28.0 + 8.0
    }

    /// The typed fields for the chosen action type. Returns true when one changed.
    fn action_inputs(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft, width: f32) -> bool {
        let inputs = &mut draft.inputs;
        let mut changed = false;
        let title = ACTIONS.iter().find(|(id, _)| *id == inputs.action).map(|(_, t)| *t).unwrap_or("Wait");
        let mut action = inputs.action;
        combo("action-type", page.tr(title), width).show_ui(ui, |ui| {
            for (id, title) in ACTIONS {
                ui.selectable_value(&mut action, id, page.tr(title));
            }
        });
        if action != inputs.action {
            inputs.action = action;
            changed = true;
        }
        match inputs.action {
            "wait" => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    changed |= spin(ui, &mut inputs.delay, 0..=600_000, width - 30.0);
                    muted(ui, "ms");
                });
            }
            "click" | "move" => {
                let half = (width - 12.0) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for (title, value) in [("X", &mut inputs.x), ("Y", &mut inputs.y)] {
                        ui.vertical(|ui| {
                            ui.set_width(half);
                            ui.spacing_mut().item_spacing.y = 4.0;
                            field_label(ui, title);
                            changed |= spin(ui, value, 0..=10_000, half);
                        });
                    }
                });
                if let Ok((width, height)) = draft.reference_ref() {
                    muted(ui, gfn_core::i18n::format(&page.tr("Reference: {width} × {height}"), &[("width", &width.to_string()), ("height", &height.to_string())]));
                }
            }
            "wheel" => {
                let half = (width - 8.0) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (title, value) in [("Horizontal · + right", &mut inputs.wheel_x), ("Vertical · + up", &mut inputs.wheel_y)] {
                        ui.vertical(|ui| {
                            ui.set_width(half);
                            ui.spacing_mut().item_spacing.y = 4.0;
                            field_label(ui, page.tr(title));
                            changed |= spin(ui, value, -120..=120, half);
                        });
                    }
                });
            }
            "button" => {
                let half = (width - 8.0) / 2.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let mut button = inputs.button;
                    combo("mouse-button", BUTTONS[button.min(BUTTONS.len() - 1)], half).show_ui(ui, |ui| {
                        for (index, name) in BUTTONS.iter().enumerate() {
                            ui.selectable_value(&mut button, index, *name);
                        }
                    });
                    let mut press = inputs.press;
                    combo("button-state", page.tr(if press { "Press" } else { "Release" }), half).show_ui(ui, |ui| {
                        ui.selectable_value(&mut press, true, page.tr("Press"));
                        ui.selectable_value(&mut press, false, page.tr("Release"));
                    });
                    if button != inputs.button || press != inputs.press {
                        inputs.button = button;
                        inputs.press = press;
                        changed = true;
                    }
                });
            }
            "key" | "down" | "up" => {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    changed |= key_field(ui, page, &mut inputs.key, width);
                    if inputs.action == "key" {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            for (index, name) in MODIFIERS.iter().enumerate() {
                                let tip = page.tr(&format!("Hold {name} with the selected key"));
                                changed |= check(ui, &mut inputs.modifiers[index], *name).on_hover_text(tip).changed();
                            }
                        });
                    }
                });
            }
            "text" => {
                let edit = egui::TextEdit::multiline(&mut inputs.text).desired_rows(3).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6));
                changed |= ui.add(edit).changed();
            }
            other => {
                let message = match other {
                    "id" => "Uses the account in Settings → Account and password.",
                    "pw" => "Uses the password saved in Windows Credential Manager. This action does not contain it.",
                    _ => "No additional input needed.",
                };
                muted(ui, page.tr(message));
            }
        }
        changed
    }

    fn shortcut(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft) {
        if draft.capturing {
            let typed = page.m.captured.take().map(Typed::Chord).or_else(|| typed_key(ui));
            match typed {
                Some(Typed::Chord(chord)) => {
                    let label = shortcut_label(chord).unwrap_or_default();
                    let error = if label.is_empty() {
                        Some("Choose F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift.".to_string())
                    } else {
                        shortcut_error("macro", &label).map(String::from)
                    };
                    let conflict = || {
                        if page.m.app_shortcuts().contains(&label) {
                            return Some("That key is already an app shortcut in Settings. Choose another key.".to_string());
                        }
                        let mut probe = draft.m.clone();
                        probe.shortcut = label.clone();
                        page.m.library.shortcut_conflict(&probe)
                    };
                    match error.or_else(conflict) {
                        Some(error) => draft.shortcut_status = error,
                        None => {
                            draft.m.shortcut = label;
                            draft.capturing = false;
                            draft.shortcut_status.clear();
                            page.cmd(Command::Capture(None));
                        }
                    }
                }
                Some(Typed::Clear) => {
                    draft.m.shortcut.clear();
                    draft.capturing = false;
                    draft.shortcut_status.clear();
                    page.cmd(Command::Capture(None));
                }
                Some(Typed::Cancel) => {
                    draft.capturing = false;
                    draft.shortcut_status.clear();
                    page.cmd(Command::Capture(None));
                }
                Some(Typed::Other) => draft.shortcut_status = "Use F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift. Esc cancels.".into(),
                None => {}
            }
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            field_label(ui, page.tr("Shortcut"));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let label = if draft.capturing {
                    page.tr("Press a key…")
                } else if draft.m.shortcut.is_empty() {
                    page.tr("Not set")
                } else {
                    draft.m.shortcut.clone()
                };
                let button = egui::Button::new(RichText::new(label).font(font(13.0, 600))).min_size(egui::vec2(110.0, 28.0)).selected(draft.capturing);
                if ui.add(button).clicked() {
                    draft.capturing = !draft.capturing;
                    draft.shortcut_status = if draft.capturing { "Use F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift. Esc cancels.".into() } else { String::new() };
                    page.cmd(Command::Capture(draft.capturing.then_some(CaptureOwner::Macro)));
                }
                if icon_button(ui, "edit-clear", &page.tr("Clear shortcut"), !draft.m.shortcut.is_empty()).clicked() {
                    draft.m.shortcut.clear();
                    if draft.capturing {
                        draft.capturing = false;
                        page.cmd(Command::Capture(None));
                    }
                    draft.shortcut_status.clear();
                }
            });
            muted(ui, page.tr("Runs this macro while its game is focused in GFN. Other games may use the same key."));
            if !draft.shortcut_status.is_empty() {
                ui.add(egui::Label::new(RichText::new(page.tr(&draft.shortcut_status)).color(DANGER).size(11.0)).wrap());
            }
        });
    }

    // ----- recording -----

    /// One click arms recording with the current options (quick_record).
    pub(super) fn quick_record(&mut self, page: &mut Page, draft: &mut Draft) {
        draft.recording = true;
        draft.section = Section::Actions;
        match arm_request(draft) {
            Ok(request) => {
                self.status.clear();
                page.cmd(Command::ArmRecording(request));
            }
            Err(error) => {
                draft.recording = false;
                self.say(error, true);
            }
        }
    }

    fn record_back(&mut self, page: &mut Page, draft: &mut Draft) {
        if page.m.armed() {
            page.cmd(Command::CancelRecording);
        }
        draft.recording = false;
        self.status.clear();
    }

    /// Recording options and Arm / Cancel; F9 in the game then starts and stops capture.
    fn record_page(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft) {
        let armed = page.m.armed();
        let running = page.m.recording.is_some() && !armed;
        if !running && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.record_back(page, draft);
            return;
        }
        let width = ui.available_width();
        let controls = 28.0;
        let height = (ui.available_height() - controls - 8.0).max(40.0);
        super::super::scroll(ui, egui::ScrollArea::vertical().id_salt("record").max_height(height).auto_shrink([false, false]), |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            section(ui, page.tr("Record actions"));
            muted(ui, page.tr(if armed { "Recording armed. Return to your game and press F9." } else { "Esc is recorded. F9 starts/stops recording." }));
            ui.add_enabled_ui(!armed && !running, |ui| {
                check(ui, &mut draft.record_keyboard, page.tr("Keyboard")).on_hover_text(page.tr("Record keyboard presses, releases and held keys"));
                check(ui, &mut draft.record_mouse, page.tr("Mouse"))
                    .on_hover_text(page.tr("Record menu clicks, drags and scroll. Locked-camera movement is not supported."));
                field_label(ui, page.tr("Add recorded actions"));
                let title = if draft.record_replace { "Replace current actions" } else { "Append to current actions" };
                let mut replace = draft.record_replace;
                combo("record-mode", page.tr(title), width).show_ui(ui, |ui| {
                    ui.selectable_value(&mut replace, true, page.tr("Replace current actions"));
                    ui.selectable_value(&mut replace, false, page.tr("Append to current actions"));
                });
                draft.record_replace = replace;
            });
            muted(ui, page.tr("Typed keys are captured. Use saved credentials for login."));
        });
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.horizontal(|ui| {
                let title = if armed { "Cancel recording" } else { "Arm recording" };
                if ui.add_enabled(!running, egui::Button::new(page.tr(title)).with_class(PRIMARY)).clicked() {
                    if armed {
                        page.cmd(Command::CancelRecording);
                    } else {
                        match arm_request(draft) {
                            Ok(request) => {
                                self.status.clear();
                                page.cmd(Command::ArmRecording(request));
                            }
                            Err(error) => self.say(error, true),
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let detail = [
                        "Focus your matching game, then F9 starts/stops capture. Leaving the game stops it.",
                        "Timing is preserved with a 0 ms action delay. Review, then Save; nothing is saved automatically.",
                        "Use saved account/password actions for credentials. F9/F10/F12 are excluded. VPN, hotspot shortcuts and anti-AFK pause during recording. Limit: 5 minutes / 1,000 actions.",
                        "Mouse capture supports menus, clicks, drags and scroll, not locked-camera movement.",
                    ]
                    .iter()
                    .map(|line| page.tr(line))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                    help(ui, &detail);
                });
            });
        });
    }

    /// Merge a finished recording into the draft, keeping the previous actions for undo.
    fn accept_recording(&mut self, page: &Page, draft: &mut Draft, result: RecordResult) {
        draft.recording = false;
        draft.section = Section::Actions;
        let count = result.steps.len();
        if count > 0 {
            draft.record_undo = Some((draft.steps.clone(), draft.numbers.step_delay.clone(), draft.numbers.login_limit.clone()));
            draft.action_error = None;
            draft.selected = None;
            draft.select(None);
            let mut steps: Vec<String> = if result.request.replace {
                draft.numbers.login_limit = "0".into();
                Vec::new()
            } else {
                draft.numbers.login_limit = result.request.prefix_limit.to_string();
                result.request.prefix.clone()
            };
            let first = steps.len();
            steps.extend(result.steps);
            draft.steps = steps;
            draft.numbers.step_delay = "0".into();
            draft.select(Some(first));
        }
        let source = if count > 0 {
            "{reason} Added {count} actions to this draft. Review, then Save."
        } else {
            "{reason} No actions added; your draft is unchanged."
        };
        let text = gfn_core::i18n::format(&page.tr(source), &[("reason", &page.tr(&result.reason)), ("count", &count.to_string())]);
        self.say(text, false);
    }
}

impl Draft {
    fn reference_ref(&self) -> Result<(i64, i64), String> {
        self.reference()
    }
}

fn discard_recording(state: &mut State, draft: &mut Draft) {
    let Some((steps, delay, limit)) = draft.record_undo.take() else { return };
    draft.action_error = None;
    draft.selected = None;
    draft.select(None);
    draft.steps = steps;
    draft.numbers.step_delay = delay;
    draft.numbers.login_limit = limit;
    state.say("Recording discarded. Previous draft actions restored.", false);
}

/// The key combo with entry: type a name or pick one from the list.
fn key_field(ui: &mut egui::Ui, page: &Page, key: &mut String, width: f32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let entry = egui::TextEdit::singleline(key).hint_text(page.tr("Choose or search a key")).desired_width(width - 34.0);
        changed |= ui.add(entry).changed();
        let button = egui::Button::image(icon(ui.ctx(), "pan-down")).min_size(egui::vec2(32.0, 32.0)).with_class(egui::ComboBox::CLASS);
        let current = key.to_lowercase();
        let filter = !current.is_empty() && !key_options().iter().any(|(_, title)| title.to_lowercase() == current);
        egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            ui.set_min_width(180.0);
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (_, title) in key_options().iter().filter(|(name, title)| {
                    !filter || title.to_lowercase().contains(&current) || name.to_lowercase().contains(&current)
                }) {
                    if ui.selectable_label(title == key, title).clicked() {
                        *key = title.clone();
                        changed = true;
                        ui.close();
                    }
                }
            });
        });
    });
    changed
}

/// A labeled entry (macro_manager.field): the muted caption 4 px above the entry.
fn labeled_entry(ui: &mut egui::Ui, title: &str, value: &mut String) -> egui::Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        field_label(ui, title);
        ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY))
    })
    .inner
}

/// What to capture for "Capture click position" (capture_point's checks).
fn capture_request(draft: &Draft) -> Result<RecordRequest, String> {
    let (width, height) = draft.reference()?;
    let pattern_text = draft.m.title_re.trim().to_string();
    if pattern_text.is_empty() || draft.m.game.trim().is_empty() {
        return Err("Set the game and title pattern in Settings before capturing a point.".into());
    }
    if !pattern::is_valid(&pattern_text) {
        return Err("Fix the game title pattern before capturing a point.".into());
    }
    Ok(RecordRequest {
        pattern: pattern_text,
        width,
        height,
        keyboard: false,
        mouse: false,
        replace: false,
        capacity: 0,
        prefix: Vec::new(),
        prefix_limit: 0,
    })
}

/// The Python editor's arm_recording checks, then what to record.
pub(super) fn arm_request(draft: &Draft) -> Result<RecordRequest, String> {
    let (width, height) = draft.reference()?;
    let pattern_text = draft.m.title_re.trim().to_string();
    if pattern_text.is_empty() || draft.m.game.trim().is_empty() {
        return Err("Choose a game in Settings before recording.".into());
    }
    if !pattern::is_valid(&pattern_text) {
        return Err("Fix the game title pattern before recording.".into());
    }
    if !(draft.record_keyboard || draft.record_mouse) {
        return Err("Choose keyboard or mouse recording.".into());
    }
    let delay = draft.numbers.step_delay.trim().parse::<i64>().map_err(|_| "Action delay must be between 0 and 10000 ms.".to_string())?;
    if !(0..=10_000).contains(&delay) {
        return Err("Action delay must be between 0 and 10000 ms.".into());
    }
    let mut prefix = Vec::new();
    if !draft.record_replace {
        for step in &draft.steps {
            prefix.push(step.clone());
            if delay > 0 {
                prefix.push(format!("wait:{delay}"));
            }
        }
    }
    let capacity = gfn_core::recorder::CAPACITY as i64 - prefix.len() as i64;
    if capacity < 10 {
        return Err("Not enough space to append. Choose Replace current actions or remove some actions.".into());
    }
    let limit = draft.numbers.login_limit.trim().parse::<i64>().unwrap_or(0);
    Ok(RecordRequest {
        pattern: pattern_text,
        width,
        height,
        keyboard: draft.record_keyboard,
        mouse: draft.record_mouse,
        replace: draft.record_replace,
        capacity: capacity as usize,
        prefix,
        prefix_limit: limit * if delay > 0 { 2 } else { 1 },
    })
}

/// save_draft: the fields into the macro, validated, secrets to the keyring.
fn save_draft(page: &mut Page, draft: &mut Draft) -> Result<(), String> {
    let mut m = draft.m.clone();
    let number = |text: &str, title: &str, range: std::ops::RangeInclusive<i64>| {
        text.trim()
            .parse::<i64>()
            .map(|v| v.clamp(*range.start(), *range.end()))
            .map_err(|_| format!("Enter a whole number for {title}."))
    };
    m.repeat = number(&draft.numbers.repeat, "Repeats", 1..=100)?;
    m.repeat_delay = number(&draft.numbers.repeat_delay, "Repeat delay · ms (1000 = 1 s)", 0..=600_000)?;
    m.step_delay = number(&draft.numbers.step_delay, "Action delay · ms (1000 = 1 s)", 0..=10_000)?;
    m.jitter = number(&draft.numbers.jitter, "Random delay · %", 0..=50)?;
    m.ref_width = number(&draft.numbers.ref_width, "Reference width", 1..=10_000)?;
    m.ref_height = number(&draft.numbers.ref_height, "Reference height", 1..=10_000)?;
    m.login_limit = number(&draft.numbers.login_limit, "Login action limit", 0..=1000)?;
    m.name = m.name.trim().to_string();
    m.game = m.game.trim().to_string();
    m.title_re = m.title_re.trim().to_string();
    m.description = m.description.trim().to_string();
    m.schedule = if m.kind == "normal" { gfn_core::schedule::normalize(&m.schedule).map_err(|e| e.to_string())? } else { String::new() };
    m.steps = draft.steps.clone();
    m.auto = m.auto && m.is_login();
    m.source_profile.clear();
    if !m.is_login() {
        m.login_limit = 0;
    }
    if let Some(conflict) = page.m.library.shortcut_conflict(&m) {
        return Err(conflict);
    }
    let placeholders = [page.tr("New macro"), page.tr("New login"), "New macro".into(), "New login".into(), String::new()];
    if !m.game.is_empty() && placeholders.contains(&m.name) {
        m.name = default_name(page, &m.kind, &m.game);
    }
    for (value, title) in [(&m.name, "a macro name"), (&m.game, "a game"), (&m.title_re, "a game window title")] {
        if value.is_empty() {
            return Err(format!("Choose or enter {title} in Settings."));
        }
    }
    let account = draft.account.trim().to_string();
    m.user = account.clone();
    validate(&m).map_err(|e| e.to_string())?;
    if (m.is_login() || m.steps.iter().any(|s| s == "id")) && account.is_empty() {
        return Err("Enter an account in Settings → Account and password.".into());
    }
    if !draft.password.is_empty() {
        // Never overwrite a shared legacy, imported or duplicated password entry.
        m.credential_key = Library::store_secret(&CredentialStore, "password", &draft.password).map_err(|e| e.to_string())?;
    }
    if !account.is_empty() {
        if m.account_key.is_empty() || account != draft.original_user {
            m.account_key = Library::store_secret(&CredentialStore, "account", &account).map_err(|e| e.to_string())?;
        }
        m.user.clear();
    }
    page.m.library.put(m.clone()).map_err(|e| e.to_string())?;
    draft.password.clear();
    draft.m = m;
    draft.original_user = account.clone();
    draft.loaded_account = account;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> Draft {
        Draft::new(gfn_core::library::new_macro("normal").unwrap(), false, String::new(), Vec::new())
    }

    #[test]
    fn an_untouched_draft_closes_at_once() {
        let mut draft = draft();
        assert!(!draft.unsaved());
        assert!(draft.confirm_leave());
    }

    #[test]
    fn unsaved_edits_need_a_second_back() {
        let mut draft = draft();
        draft.steps.push("wait:100".into());
        assert!(draft.unsaved());
        assert!(!draft.confirm_leave());
        assert!(draft.confirm_leave());
        // An edit after the warning asks again; undoing every edit needs no warning.
        draft.numbers.repeat = "7".into();
        assert!(!draft.confirm_leave());
        draft.numbers.repeat = "1".into();
        draft.steps.pop();
        assert!(!draft.unsaved() && draft.confirm_leave());
    }
}
