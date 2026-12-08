//! Macro Studio: the library, the macro editor, the trash and the run history.

use eframe::egui::{self, RichText};
use gfn_core::detection::game_name;
use gfn_core::library::{Library, Macro, Secrets, new_macro, validate};
use gfn_core::pattern;
use gfn_core::settings::{shortcut_error, shortcut_label};
use gfn_core::steps::parse_step;
use gfn_windows::credentials::CredentialStore;

use super::{ACCENT, DANGER, MUTED, Page, SUCCESS, Typed, danger, help, muted, primary, section, typed_key};
use crate::controller::Command;
use crate::model::{CaptureOwner, RecordRequest, RecordResult, View};

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Tab {
    #[default]
    Library,
    Trash,
    History,
    Workflows,
}

struct Draft {
    m: Macro,
    is_new: bool,
    steps: String,
    account: String,
    loaded_account: String,
    password: String,
    capturing: bool,
    confirm_delete: bool,
    /// The recording page replaces the form while it is open.
    recording: bool,
    record_keyboard: bool,
    record_mouse: bool,
    record_replace: bool,
    /// The actions, action delay and login limit from before the last recording.
    record_undo: Option<(String, i64, i64)>,
}

#[derive(Default)]
pub struct State {
    tab: Tab,
    workflows: super::workflows::State,
    search: String,
    draft: Option<Draft>,
    status: String,
    error: bool,
}

impl State {
    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.error = error;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        if self.draft.is_none() {
            // The editor that asked for this recording is gone: nothing to merge into.
            if let Some(result) = page.m.record_result.take() {
                self.say(result.reason, false);
                page.cmd(Command::AcknowledgeRecording);
            }
            if let Some(notice) = page.m.record_notice.take() {
                self.say(notice, true);
            }
        }
        if self.draft.is_some() {
            self.editor(ui, page);
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("←").on_hover_text(page.tr("Back")).clicked() {
                page.cmd(Command::Show(View::Picker));
            }
            super::heading(ui, page.tr("Macro Studio"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("×").on_hover_text(page.tr("Close")).clicked() {
                    page.cmd(Command::Close);
                }
            });
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            page.cmd(Command::Show(View::Picker));
        }
        ui.horizontal(|ui| {
            for (tab, title) in [(Tab::Library, "Library"), (Tab::Trash, "Trash"), (Tab::History, "History"), (Tab::Workflows, "Visual Workflows")] {
                if ui.selectable_label(self.tab == tab, page.tr(title)).clicked() {
                    self.tab = tab;
                }
            }
        });
        if !self.status.is_empty() && self.tab != Tab::Workflows {
            ui.label(RichText::new(page.tr(&self.status)).color(if self.error { DANGER } else { MUTED }).size(12.0));
        }
        match self.tab {
            Tab::Workflows => self.workflows.ui(ui, page),
            Tab::Library => self.library(ui, page),
            Tab::Trash => self.trash(ui, page),
            Tab::History => history(ui, page),
        }
    }

    // ----- library -----

    fn library(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.horizontal(|ui| {
            if ui.add(primary(page.tr("New macro"))).clicked() {
                self.open(page, None, "normal");
            }
            if ui.button(page.tr("New login")).clicked() {
                self.open(page, None, "login");
            }
        });
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(page.tr("Search macros")).desired_width(f32::INFINITY));
        let needle = self.search.to_lowercase();
        let mut games: Vec<(String, Vec<Macro>)> = Vec::new();
        for m in page.m.library.macros() {
            if !needle.is_empty() && !m.name.to_lowercase().contains(&needle) && !m.game.to_lowercase().contains(&needle) {
                continue;
            }
            let game = if m.game.is_empty() { page.tr("No game") } else { m.game.clone() };
            match games.iter_mut().find(|(g, _)| *g == game) {
                Some((_, list)) => list.push(m.clone()),
                None => games.push((game, vec![m.clone()])),
            }
        }
        games.sort_by_key(|(g, _)| g.to_lowercase());
        let mut action: Option<(&'static str, String)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if games.is_empty() {
                muted(ui, page.tr("No macros to show."));
            }
            for (game, list) in &games {
                egui::CollapsingHeader::new(RichText::new(format!("{game}  {}", list.len())).strong())
                    .id_salt(game)
                    .default_open(true)
                    .show(ui, |ui| {
                        for m in list {
                            ui.horizontal(|ui| {
                                let mut flags = vec![page.tr(if m.is_login() { "Login" } else { "Normal" })];
                                if m.auto {
                                    flags.push(page.tr("first F9"));
                                }
                                if !m.shortcut.is_empty() {
                                    flags.push(m.shortcut.clone());
                                }
                                if m.hidden {
                                    flags.push(page.tr("Hidden"));
                                }
                                if !m.enabled {
                                    flags.push(page.tr("Disabled"));
                                }
                                let color = if m.hidden || !m.enabled { MUTED } else { super::TEXT };
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button(page.tr("Duplicate")).clicked() {
                                        action = Some(("duplicate", m.id.clone()));
                                    }
                                    let hide = if m.hidden { "Show" } else { "Hide" };
                                    if ui.small_button(page.tr(hide)).clicked() {
                                        action = Some(("hide", m.id.clone()));
                                    }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        if super::row(ui, false, &m.name, &flags.join(" · "), color).on_hover_text(page.tr("Edit")).clicked() {
                                            action = Some(("edit", m.id.clone()));
                                        }
                                    });
                                });
                            });
                        }
                    });
            }
        });
        if let Some((what, id)) = action {
            let result = match what {
                "edit" => {
                    let m = page.m.library.get(&id).cloned();
                    if let Some(m) = m {
                        self.open(page, Some(m), "");
                    }
                    Ok(None)
                }
                "hide" => page.m.library.hide(&id).map(|_| Some("Saved.")),
                _ => page.m.library.duplicate(&id).map(|_| Some("Macro duplicated.")),
            };
            match result {
                Ok(Some(text)) => {
                    self.say(text, false);
                    page.cmd(Command::LibraryChanged);
                }
                Ok(None) => {}
                Err(error) => self.say(error.to_string(), true),
            }
        }
    }

    fn trash(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let trash: Vec<Macro> = page.m.library.trash().iter().rev().cloned().collect();
        let mut restore = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if trash.is_empty() {
                muted(ui, page.tr("Trash is empty."));
            }
            for m in &trash {
                ui.horizontal(|ui| {
                    ui.label(format!("{}   {}", m.name, m.game));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(page.tr("Restore")).clicked() {
                            restore = Some(m.id.clone());
                        }
                    });
                });
            }
        });
        if let Some(id) = restore {
            match page.m.library.restore(&id) {
                Ok(()) => {
                    self.say("Macro restored.", false);
                    page.cmd(Command::LibraryChanged);
                }
                Err(error) => self.say(error.to_string(), true),
            }
        }
    }

    // ----- editor -----

    /// A new macro for the game the popup was opened over, named so it needs no typing.
    fn new_draft(page: &Page, kind: &str) -> Macro {
        let mut m = new_macro(kind).expect("valid kind");
        if let Some((window, profile)) = &page.m.game {
            let options = page.m.library.game_options(&page.m.legacy.profiles);
            let (name, pattern_text) = options
                .into_iter()
                .find(|(_, p)| pattern::search(p, &window.title))
                .unwrap_or_else(|| match profile {
                    Some(profile) => (game_name(&profile.name), profile.title_re.clone()),
                    None => (game_name(&window.title), Library::game_pattern(&window.title)),
                });
            m.game = name;
            m.title_re = pattern_text;
        }
        m.name = default_name(page, &m.kind, &m.game);
        m
    }

    fn open(&mut self, page: &mut Page, m: Option<Macro>, kind: &str) {
        let is_new = m.is_none();
        let mut m = m.unwrap_or_else(|| Self::new_draft(page, kind));
        if !m.source_profile.is_empty()
            && let Ok(profile) = page.m.library.resolved_profile(&CredentialStore, &m, false, None) {
                m.user = profile.user.clone();
                m.credential_key = profile.credential_key.clone();
                m.steps = profile.steps.clone();
                m.ref_width = profile.ref_width;
                m.ref_height = profile.ref_height;
                m.login_limit = profile
                    .steps
                    .iter()
                    .position(|s| s.strip_prefix("wait:").and_then(|v| v.parse::<i64>().ok()).is_some_and(|v| v >= 2000))
                    .unwrap_or(0) as i64;
            }
        let mut account = m.user.clone();
        if !m.account_key.is_empty() {
            match CredentialStore.get(&m.account_key) {
                Ok(value) => account = value,
                Err(_) => self.say("Saved account unavailable. Unlock your keyring or enter a replacement account.", true),
            }
        }
        self.draft = Some(Draft {
            steps: m.steps.join("\n"),
            m,
            is_new,
            loaded_account: account.clone(),
            account,
            password: String::new(),
            capturing: false,
            confirm_delete: false,
            recording: false,
            record_keyboard: true,
            record_mouse: true,
            record_replace: true,
            record_undo: None,
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let Some(mut draft) = self.draft.take() else { return };
        if let Some(result) = page.m.record_result.take() {
            self.accept_recording(page, &mut draft, result);
        }
        if let Some(notice) = page.m.record_notice.take() {
            draft.recording = true;
            self.say(notice, true);
        }
        if draft.recording {
            self.record_page(ui, page, &mut draft);
            self.draft = Some(draft);
            return;
        }
        let mut keep = true;
        ui.horizontal(|ui| {
            if ui.button("←").on_hover_text(page.tr("Back")).clicked() {
                keep = false;
            }
            super::heading(ui, page.tr(if draft.is_new { "New macro" } else { "Edit macro" }));
        });
        if !draft.capturing && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            keep = false;
        }
        if !self.status.is_empty() {
            ui.label(RichText::new(page.tr(&self.status)).color(if self.error { DANGER } else { MUTED }).size(12.0));
        }
        let steps_error = draft.steps.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate().find_map(|(index, line)| {
            parse_step(line).err().map(|e| format!("{} {}: {e}", page.tr("Action"), index + 1))
        });
        let bottom = 44.0;
        egui::ScrollArea::vertical().max_height((ui.available_height() - bottom).max(80.0)).auto_shrink([false, false]).show(ui, |ui| {
            section(ui, page.tr("Identity"));
            field(ui, &page.tr("Macro name"), &mut draft.m.name);
            ui.horizontal(|ui| {
                ui.label(page.tr("Macro type"));
                for (kind, title) in [("normal", "Normal"), ("login", "Login")] {
                    if ui.selectable_label(draft.m.kind == kind, page.tr(title)).clicked() {
                        draft.m.kind = kind.into();
                    }
                }
            });
            ui.label(page.tr("Game"));
            let options = page.m.library.game_options(&page.m.legacy.profiles);
            egui::ComboBox::from_id_salt("game")
                .width(ui.available_width())
                .selected_text(if draft.m.game.is_empty() { page.tr("Choose a game") } else { draft.m.game.clone() })
                .show_ui(ui, |ui| {
                    for (name, pattern_text) in &options {
                        if ui.selectable_label(draft.m.title_re == *pattern_text, name).clicked() {
                            draft.m.game = name.clone();
                            draft.m.title_re = pattern_text.clone();
                        }
                    }
                });
            field(ui, &page.tr("Window title pattern"), &mut draft.m.title_re);
            if !draft.m.title_re.is_empty() && !pattern::is_valid(&draft.m.title_re) {
                ui.label(RichText::new(page.tr("Enter a valid window title pattern.")).color(DANGER).size(12.0));
            }
            ui.checkbox(&mut draft.m.enabled, page.tr("Enabled"));
            if draft.m.is_login() {
                ui.checkbox(&mut draft.m.auto, page.tr("Run on first F9"));
            }
            self.shortcut(ui, page, &mut draft);

            if draft.m.is_login() || draft.steps.lines().any(|l| l.trim() == "id") {
                section(ui, page.tr("Account and password"));
                field(ui, &page.tr("Account / email"), &mut draft.account);
                ui.label(page.tr("New password (optional)"));
                ui.add(egui::TextEdit::singleline(&mut draft.password).password(true).desired_width(f32::INFINITY));
            }

            section(ui, page.tr("Playback"));
            number(ui, &page.tr("Repeats"), &mut draft.m.repeat, 1..=1000);
            number(ui, &page.tr("Repeat delay · ms"), &mut draft.m.repeat_delay, 0..=600_000);
            number(ui, &page.tr("Action delay · ms"), &mut draft.m.step_delay, 0..=60_000);
            if draft.m.is_login() {
                number(ui, &page.tr("Login action limit"), &mut draft.m.login_limit, 0..=1000);
            }
            number(ui, &page.tr("Reference width"), &mut draft.m.ref_width, 1..=16_384);
            number(ui, &page.tr("Reference height"), &mut draft.m.ref_height, 1..=16_384);

            section(ui, page.tr("Action sequence"));
            muted(ui, page.tr("One action per line: id, pw, tab, enter, clear, wait:500, click:960,540, key:ctrl+a, text:hello"));
            ui.add(egui::TextEdit::multiline(&mut draft.steps).code_editor().desired_rows(10).desired_width(f32::INFINITY));
            if let Some(error) = &steps_error {
                ui.label(RichText::new(error).color(DANGER).size(12.0));
            }
            ui.horizontal(|ui| {
                if draft.record_undo.is_some()
                    && ui.button(page.tr("Discard recording")).on_hover_text(page.tr("Discard recording and restore the actions from before it")).clicked()
                    && let Some((steps, delay, limit)) = draft.record_undo.take()
                {
                    draft.steps = steps;
                    draft.m.step_delay = delay;
                    draft.m.login_limit = limit;
                    self.say("Recording discarded. Previous draft actions restored.", false);
                }
            });
            if !draft.is_new {
                ui.add_space(8.0);
                if draft.confirm_delete {
                    ui.horizontal(|ui| {
                        ui.label(page.tr("Move this macro to the trash?"));
                        if ui.add(danger(page.tr("Delete"))).clicked() {
                            match page.m.library.delete(&draft.m.id) {
                                Ok(()) => {
                                    self.say("Macro moved to the trash.", false);
                                    page.cmd(Command::LibraryChanged);
                                    keep = false;
                                }
                                Err(error) => self.say(error.to_string(), true),
                            }
                        }
                        if ui.button(page.tr("Cancel")).clicked() {
                            draft.confirm_delete = false;
                        }
                    });
                } else if ui.button(RichText::new(page.tr("Delete macro")).color(DANGER)).clicked() {
                    draft.confirm_delete = true;
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(steps_error.is_none(), primary(page.tr("Save"))).clicked() {
                match save(page, &mut draft) {
                    Ok(()) => {
                        self.say("Macro saved. Hide removes it from the picker and first-F9 auto login.", false);
                        page.cmd(Command::LibraryChanged);
                        keep = false;
                    }
                    Err(error) => self.say(error.to_string(), true),
                }
            }
            if ui.button(page.tr("Discard")).clicked() {
                keep = false;
                self.status.clear();
            }
            if ui.button(page.tr("Record actions")).on_hover_text(page.tr("Recording options")).clicked() {
                draft.recording = true;
                self.status.clear();
            }
            if !draft.is_new && page.m.game.is_some() && ui.button(page.tr("Run")).clicked() {
                page.cmd(Command::Run { id: draft.m.id.clone(), full: false, account: None });
            }
        });
        if keep {
            self.draft = Some(draft);
        } else {
            if draft.capturing {
                page.cmd(Command::Capture(None));
            }
            page.cmd(Command::AcknowledgeRecording);
        }
    }

    /// Recording options and Arm / Cancel; F9 in the game then starts and stops capture.
    fn record_page(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft) {
        let armed = page.m.armed();
        let running = page.m.recording.is_some() && !armed;
        let mut back = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(!running, egui::Button::new("←")).on_hover_text(page.tr("Back")).clicked() {
                back = true;
            }
            super::heading(ui, page.tr("Record actions"));
        });
        if !running && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            back = true;
        }
        if !self.status.is_empty() {
            ui.label(RichText::new(page.tr(&self.status)).color(if self.error { DANGER } else { MUTED }).size(12.0));
        }
        muted(ui, page.tr(if armed { "Recording armed. Return to your game and press F9." } else { "Esc is recorded. F9 starts/stops recording." }));
        ui.add_space(6.0);
        ui.add_enabled_ui(!armed && !running, |ui| {
            ui.checkbox(&mut draft.record_keyboard, page.tr("Keyboard")).on_hover_text(page.tr("Record keyboard presses, releases and held keys"));
            ui.checkbox(&mut draft.record_mouse, page.tr("Mouse"))
                .on_hover_text(page.tr("Record menu clicks, drags and scroll. Locked-camera movement is not supported."));
            ui.add_space(4.0);
            ui.label(page.tr("Add recorded actions"));
            ui.radio_value(&mut draft.record_replace, true, page.tr("Replace current actions"));
            ui.radio_value(&mut draft.record_replace, false, page.tr("Append to current actions"));
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(page.tr("Typed keys are captured. Use saved credentials for login.")).color(MUTED).size(12.0)).wrap());
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.horizontal(|ui| {
                let title = if armed { "Cancel recording" } else { "Arm recording" };
                if ui.add_enabled(!running, primary(page.tr(title))).clicked() {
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
                    let mut detail = String::new();
                    for line in [
                        "Focus your matching game, then F9 starts/stops capture. Leaving the game stops it.",
                        "Timing is preserved with a 0 ms action delay. Review, then Save; nothing is saved automatically.",
                        "Use saved account/password actions for credentials. F9/F10/F12 are excluded. VPN, hotspot shortcuts and anti-AFK pause during recording. Limit: 5 minutes / 1,000 actions.",
                        "Mouse capture supports menus, clicks, drags and scroll, not locked-camera movement.",
                    ] {
                        if !detail.is_empty() {
                            detail.push_str("\n\n");
                        }
                        detail.push_str(&page.tr(line));
                    }
                    help(ui, &detail);
                });
            });
        });
        if back {
            if armed {
                page.cmd(Command::CancelRecording);
            }
            draft.recording = false;
            self.status.clear();
        }
    }

    /// Merge a finished recording into the draft, keeping the previous actions for undo.
    fn accept_recording(&mut self, page: &Page, draft: &mut Draft, result: RecordResult) {
        draft.recording = false;
        let count = result.steps.len();
        if count > 0 {
            draft.record_undo = Some((draft.steps.clone(), draft.m.step_delay, draft.m.login_limit));
            let mut lines: Vec<String> = if result.request.replace {
                draft.m.login_limit = 0;
                Vec::new()
            } else {
                draft.m.login_limit = result.request.prefix_limit;
                result.request.prefix.clone()
            };
            lines.extend(result.steps);
            draft.steps = lines.join("\n");
            draft.m.step_delay = 0;
        }
        let source = if count > 0 {
            "{reason} Added {count} actions to this draft. Review, then Save."
        } else {
            "{reason} No actions added; your draft is unchanged."
        };
        let text = gfn_core::i18n::format(&page.tr(source), &[("reason", &page.tr(&result.reason)), ("count", &count.to_string())]);
        self.say(text, false);
    }

    fn shortcut(&mut self, ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft) {
        if draft.capturing {
            let typed = page.m.captured.take().map(Typed::Chord).or_else(|| typed_key(ui));
            match typed {
                Some(Typed::Chord(chord)) => {
                    let label = if chord.0 <= 7 && (0x70..=0x7b).contains(&chord.1) { shortcut_label(chord) } else { String::new() };
                    match shortcut_error("macro", &label) {
                        Some(error) => self.say(error, true),
                        None if page.m.app_shortcuts().contains(&label) => {
                            self.say("That key is already an app shortcut in Settings. Choose another key.", true)
                        }
                        None => {
                            draft.m.shortcut = label;
                            draft.capturing = false;
                            self.status.clear();
                            page.cmd(Command::Capture(None));
                        }
                    }
                }
                Some(Typed::Clear) => {
                    draft.m.shortcut.clear();
                    draft.capturing = false;
                    page.cmd(Command::Capture(None));
                }
                Some(Typed::Cancel) => {
                    draft.capturing = false;
                    page.cmd(Command::Capture(None));
                }
                Some(Typed::Other) => self.say("Use F1–F12 with optional Ctrl, Alt or Shift. Esc cancels.", true),
                None => {}
            }
        }
        ui.horizontal(|ui| {
            ui.label(page.tr("Shortcut"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !draft.m.shortcut.is_empty() && ui.button("×").on_hover_text(page.tr("Clear shortcut")).clicked() {
                    draft.m.shortcut.clear();
                }
                let label = if draft.capturing {
                    page.tr("Press a key…")
                } else if draft.m.shortcut.is_empty() {
                    page.tr("Not set")
                } else {
                    draft.m.shortcut.clone()
                };
                if ui.selectable_label(draft.capturing, RichText::new(label).color(ACCENT)).clicked() {
                    draft.capturing = !draft.capturing;
                    page.cmd(Command::Capture(draft.capturing.then_some(CaptureOwner::Macro)));
                }
            });
        });
    }
}

/// The Python editor's arm_recording checks, then what to record.
fn arm_request(draft: &Draft) -> Result<RecordRequest, String> {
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
    let delay = draft.m.step_delay;
    if !(0..=10_000).contains(&delay) {
        return Err("Action delay must be between 0 and 10000 ms.".into());
    }
    let mut prefix = Vec::new();
    if !draft.record_replace {
        for line in draft.steps.lines().map(str::trim).filter(|l| !l.is_empty()) {
            prefix.push(line.to_string());
            if delay > 0 {
                prefix.push(format!("wait:{delay}"));
            }
        }
    }
    let capacity = gfn_core::recorder::CAPACITY as i64 - prefix.len() as i64;
    if capacity < 10 {
        return Err("Not enough space to append. Choose Replace current actions or remove some actions.".into());
    }
    Ok(RecordRequest {
        pattern: pattern_text,
        width: draft.m.ref_width,
        height: draft.m.ref_height,
        keyboard: draft.record_keyboard,
        mouse: draft.record_mouse,
        replace: draft.record_replace,
        capacity: capacity as usize,
        prefix,
        prefix_limit: draft.m.login_limit * if delay > 0 { 2 } else { 1 },
    })
}

fn default_name(page: &Page, kind: &str, game: &str) -> String {
    if game.is_empty() {
        return page.tr(if kind == "login" { "New login" } else { "New macro" });
    }
    if kind == "login" {
        return gfn_core::i18n::format(&page.tr("{game} login"), &[("game", game)]);
    }
    let macros = page.m.library.macros();
    let mut number = 1 + macros.iter().filter(|m| m.game == game && m.kind == "normal").count();
    loop {
        let name = gfn_core::i18n::format(&page.tr("{game} macro {number}"), &[("game", game), ("number", &number.to_string())]);
        if !macros.iter().any(|m| m.name == name) {
            return name;
        }
        number += 1;
    }
}

/// The Python editor's save_draft: validate, store new secrets, then put.
fn save(page: &mut Page, draft: &mut Draft) -> gfn_core::Result<()> {
    let mut m = draft.m.clone();
    m.name = m.name.trim().to_string();
    m.game = m.game.trim().to_string();
    m.title_re = m.title_re.trim().to_string();
    m.steps = draft.steps.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    m.auto = m.auto && m.is_login();
    m.source_profile.clear();
    if !m.is_login() {
        m.login_limit = 0;
    }
    let placeholders = [page.tr("New macro"), page.tr("New login"), "New macro".into(), "New login".into(), String::new()];
    if !m.game.is_empty() && placeholders.contains(&m.name) {
        m.name = default_name(page, &m.kind, &m.game);
    }
    for (value, title) in [(&m.name, "a macro name"), (&m.game, "a game"), (&m.title_re, "a game window title")] {
        if value.is_empty() {
            gfn_core::bail!("Choose or enter {title} in Settings.");
        }
    }
    let account = draft.account.trim().to_string();
    m.user = account.clone();
    validate(&m)?;
    if (m.is_login() || m.steps.iter().any(|s| s == "id")) && account.is_empty() {
        gfn_core::bail!("Enter an account in Settings → Account and password.");
    }
    if let Some(conflict) = page.m.library.shortcut_conflict(&m) {
        gfn_core::bail!("{conflict}");
    }
    if !draft.password.is_empty() {
        // Never overwrite a shared legacy, imported or duplicated password entry.
        m.credential_key = Library::store_secret(&CredentialStore, "password", &draft.password)?;
    }
    if !account.is_empty() {
        if m.account_key.is_empty() || account != draft.loaded_account {
            m.account_key = Library::store_secret(&CredentialStore, "account", &account)?;
        }
        m.user.clear();
    }
    page.m.library.put(m)?;
    draft.password.clear();
    Ok(())
}

fn field(ui: &mut egui::Ui, title: &str, value: &mut String) {
    ui.label(title);
    ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
}

fn number(ui: &mut egui::Ui, title: &str, value: &mut i64, range: std::ops::RangeInclusive<i64>) {
    ui.horizontal(|ui| {
        ui.label(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::DragValue::new(value).range(range));
        });
    });
}

fn history(ui: &mut egui::Ui, page: &mut Page) {
    let entries: Vec<gfn_core::history::Entry> = page.m.history.entries.iter().rev().cloned().collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if entries.is_empty() {
            muted(ui, page.tr("No runs yet."));
        }
        for entry in entries {
            let color = match entry.status.as_str() {
                "Completed" => SUCCESS,
                "Cancelled" => MUTED,
                _ => DANGER,
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(color));
                ui.label(&entry.name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    muted(ui, format!("{} · {:.1}s · {}", page.tr(&entry.status), entry.duration, ago(now - entry.at)));
                });
            });
        }
    });
}

fn ago(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}
