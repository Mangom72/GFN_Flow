//! Macro Studio: the library (with its hidden and deleted filters), the macro editor, import /
//! export and the run history.

use eframe::egui::{self, RichText};
use egui::class::HasClasses as _;
use gfn_core::detection::game_name;
use gfn_core::library::{Library, Macro, Secrets, new_macro};
use gfn_core::pattern;
use gfn_windows::credentials::CredentialStore;

use super::{
    ACCENT, DANGER, DANGER_CLASS, LINE, MUTED, PRIMARY, Page, RAISED, SUCCESS, TEXT, font, group_empty, group_header,
    help, icon, icon_button, icon_button_class, muted, rule, section,
};
use crate::controller::Command;
use crate::model::View;

mod accounts;
mod editor;

use editor::Draft;

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Tab {
    #[default]
    Library,
    History,
    Workflows,
}

const TABS: [(Tab, &str, &str); 3] = [
    (Tab::Library, "Library", "view-list"),
    (Tab::History, "History", "document-open-recent"),
    (Tab::Workflows, "Visual Workflows", "image-x-generic"),
];

/// The library filter: visible macros, all including hidden, or the deleted ones.
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Filter {
    #[default]
    Visible,
    All,
    Deleted,
}

/// The import / export page.
struct Files {
    exporting: bool,
    path: String,
    overwrite: bool,
    /// Export only the selected macro, to share it.
    only_selected: bool,
}


#[derive(Default)]
pub struct State {
    tab: Tab,
    workflows: super::workflows::State,
    search: String,
    filter: Filter,
    selected: Option<String>,
    files: Option<Files>,
    draft: Option<Draft>,
    /// Login accounts of the macro being edited, over the editor.
    accounts: Option<accounts::Accounts>,
    status: String,
    error: bool,
    /// The header's back button was pressed while a page below the tabs was open.
    back: bool,
    focus_search: bool,
    /// Whether the search entry had focus last frame, so Esc there clears the query first
    /// (Gtk.SearchEntry stop-search); egui drops the focus on Esc before the page runs.
    search_focused: bool,
}

impl State {
    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.error = error;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        if std::mem::take(&mut page.m.record_new) {
            self.record_new(page);
        }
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
        ui.spacing_mut().item_spacing.y = 10.0;
        self.header(ui, page);
        self.shortcuts(ui, page);
        // The notice line sits under every page (.status: a top border, 8 px padding).
        let notice = !self.status.is_empty() && !(self.tab == Tab::Workflows && self.draft.is_none() && self.files.is_none());
        let notice_height = if notice { 10.0 + 1.0 + 8.0 + 14.0 } else { 0.0 };
        let size = egui::vec2(ui.available_width(), (ui.available_height() - notice_height).max(40.0));
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            ui.spacing_mut().item_spacing.y = 8.0;
            if self.accounts.is_some() {
                self.accounts_page(ui, page);
            } else if self.draft.is_some() {
                self.editor(ui, page);
            } else if self.files.is_some() {
                self.files(ui, page);
            } else {
                self.tabs(ui, page);
                ui.add_space(2.0);
                match self.tab {
                    Tab::Workflows => self.workflows.ui(ui, page),
                    Tab::Library => self.library(ui, page),
                    Tab::History => history(ui, page),
                }
            }
        });
        if notice {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(10.0);
            rule(ui);
            ui.add_space(8.0);
            let text = page.tr(&self.status);
            let color = if self.error { DANGER } else { MUTED };
            ui.add(egui::Label::new(RichText::new(&text).color(color).size(11.0)).truncate()).on_hover_text(&text);
        }
    }

    /// Where the back button goes from here, as macro_manager.back_target().
    fn back_target(&self) -> &'static str {
        if self.accounts.is_some() {
            return "Back to macro";
        }
        match &self.draft {
            Some(draft) if draft.recording => "Back to actions",
            Some(_) => "Back to library",
            None if self.files.is_none() && self.tab == Tab::Workflows && self.workflows.editing() => "Back to workflows",
            None if self.files.is_some() || self.tab != Tab::Library => "Back to library",
            None => "Back to game macros",
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let target = self.back_target();
            let running = page.m.recording.is_some() && !page.m.armed();
            if icon_button(ui, "go-previous", &page.tr(target), !running).clicked() {
                self.go_back(page);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, "window-close", &page.tr("Close"), true).clicked() {
                    page.cmd(Command::Close);
                }
                if icon_button(ui, "emblem-system", &page.tr("Settings"), true).clicked() {
                    page.cmd(Command::Show(View::Settings));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    super::heading(ui, page.tr("Macro Studio"));
                });
            });
        });
    }

    fn go_back(&mut self, page: &mut Page) {
        if self.draft.is_some() || self.accounts.is_some() {
            self.back = true; // The editor handles it: it may need to confirm leaving.
        } else if self.files.is_some() {
            self.files = None;
        } else if self.tab == Tab::Workflows && self.workflows.editing() {
            self.workflows.back();
        } else if self.tab != Tab::Library {
            self.tab = Tab::Library;
        } else {
            page.cmd(Command::Show(View::Picker));
        }
    }

    /// Ctrl+1–3 tabs, Ctrl+F search, Ctrl+N new macro, Esc back / unselect, Delete.
    fn shortcuts(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let browsing = self.draft.is_none() && self.files.is_none();
        let (keys, find, new, escape, delete) = ui.input_mut(|i| {
            let keys = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3].map(|key| i.consume_key(egui::Modifiers::CTRL, key));
            (
                keys,
                i.consume_key(egui::Modifiers::CTRL, egui::Key::F),
                browsing && self.tab != Tab::Workflows && i.consume_key(egui::Modifiers::CTRL, egui::Key::N),
                browsing && i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Delete),
            )
        });
        if browsing && let Some(index) = keys.iter().position(|pressed| *pressed) {
            self.tab = TABS[index].0;
        }
        if find && self.draft.is_none() {
            self.files = None;
            self.tab = Tab::Library;
            self.focus_search = true;
        }
        if new {
            self.open(page, None, "normal");
        }
        if escape && self.search_focused && !self.search.is_empty() {
            self.search.clear();
        } else if escape {
            if self.tab == Tab::Workflows && self.workflows.editing() {
                self.workflows.back();
            } else if self.tab != Tab::Library {
                self.tab = Tab::Library;
            } else if self.selected.is_some() {
                self.selected = None;
            } else {
                page.cmd(Command::Close);
            }
        }
        // The focus is read first: loading a TextEdit's state inside memory() would lock the
        // context twice and hang.
        let focused = ui.memory(|m| m.focused());
        let typing = focused.is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
        if delete && browsing && self.tab == Tab::Library && !typing {
            self.act(page, "delete");
        }
    }

    /// The icon tabs (.studio-tabs): the open one is raised, underlined and shows its title.
    fn tabs(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let top = ui.cursor().top();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (tab, title, icon_name) in TABS {
                let open = self.tab == tab;
                let title = page.tr(title);
                let label = open.then(|| ui.painter().layout_no_wrap(title.clone(), font(13.0, 600), TEXT));
                let width = 10.0 + 16.0 + label.as_ref().map_or(0.0, |g| 5.0 + g.size().x);
                let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 32.0), egui::Sense::click());
                let hovered = response.hovered();
                let color = if open || hovered { TEXT } else { MUTED };
                if open {
                    let radius = egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
                    ui.painter().rect_filled(rect, radius, RAISED);
                    let line = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 2.0), rect.max);
                    ui.painter().rect_filled(line, 0, ACCENT);
                }
                if response.has_focus() {
                    ui.painter().rect_stroke(rect, 5, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
                }
                let middle = rect.center().y - 1.0;
                let image = egui::Rect::from_min_size(egui::pos2(rect.left() + 5.0, middle - 8.0), egui::vec2(16.0, 16.0));
                icon(ui.ctx(), icon_name).tint(color).paint_at(ui, image);
                if let Some(galley) = label {
                    let pos = egui::pos2(image.right() + 5.0, middle - galley.size().y / 2.0);
                    ui.painter().galley(pos, galley, color);
                }
                if response.on_hover_text(&title).clicked() {
                    self.tab = tab;
                }
            }
        });
        let bottom = top + 32.0;
        let range = ui.max_rect().x_range();
        ui.painter().hline(range, bottom + 0.5, egui::Stroke::new(1.0, LINE));
    }

    // ----- library -----

    fn library(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        // Search and filter.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let filter_width = 30.0;
            let search = egui::TextEdit::singleline(&mut self.search)
                .hint_text(page.tr("Search macros or games"))
                .prefix(icon(ui.ctx(), "system-search").tint(MUTED))
                .desired_width(ui.available_width() - filter_width - 8.0);
            let response = ui.add(search);
            self.search_focused = response.has_focus();
            if std::mem::take(&mut self.focus_search) {
                response.request_focus();
            }
            // The entry's clear icon, shown once there is a query.
            if !self.search.is_empty() {
                let rect = egui::Rect::from_center_size(egui::pos2(response.rect.right() - 16.0, response.rect.center().y), egui::vec2(24.0, 24.0));
                let clear = egui::Button::image(icon(ui.ctx(), "edit-clear").tint(MUTED)).frame(false);
                if ui.put(rect, clear).on_hover_text(page.tr("Clear search")).clicked() {
                    self.search.clear();
                    response.request_focus();
                }
            }
            let button = egui::Button::image(icon(ui.ctx(), "filter").tint(MUTED));
            let (response, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                ui.set_min_width(160.0);
                for (filter, title) in [(Filter::Visible, "Visible macros"), (Filter::All, "Include hidden"), (Filter::Deleted, "Deleted macros")] {
                    if ui.button(page.tr(title)).clicked() {
                        self.filter = filter;
                        self.selected = None;
                        ui.close();
                    }
                }
            });
            response.on_hover_text(page.tr("Filter: visible, hidden, or deleted macros"));
        });
        // The list title, Import / Export and Add.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let title = match self.filter {
                Filter::Visible => "Visible macros",
                Filter::All => "All macros",
                Filter::Deleted => "Deleted macros",
            };
            section(ui, page.tr(title));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let add = egui::Button::image(icon(ui.ctx(), "list-add")).with_class(PRIMARY);
                let (response, _) = egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
                    ui.set_min_width(150.0);
                    for (title, kind) in [("Login macro", "login"), ("Normal macro", "normal")] {
                        if ui.button(page.tr(title)).clicked() {
                            self.open(page, None, kind);
                            ui.close();
                        }
                    }
                });
                response.on_hover_text(page.tr("Add macro"));
                let more = egui::Button::image(icon(ui.ctx(), "view-more"));
                let (response, _) = egui::containers::menu::MenuButton::from_button(more).ui(ui, |ui| {
                    ui.set_min_width(170.0);
                    for (title, exporting) in [("Import macros…", false), ("Export macros…", true)] {
                        if ui.button(page.tr(title)).clicked() {
                            self.files = Some(Files { exporting, path: default_export_path(), overwrite: false, only_selected: false });
                            ui.close();
                        }
                    }
                });
                response.on_hover_text(page.tr("Import / Export"));
            });
        });
        let deleted = self.filter == Filter::Deleted;
        let query = self.search.to_lowercase();
        let source: Vec<Macro> = if deleted { page.m.library.trash().to_vec() } else { page.m.library.macros().to_vec() };
        let groups: Vec<(&str, &str, Vec<&Macro>)> = gfn_core::library::TYPES
            .into_iter()
            .map(|(kind, title)| {
                let members = source
                    .iter()
                    .filter(|m| m.kind == kind && !(self.filter == Filter::Visible && m.hidden))
                    .filter(|m| query.is_empty() || format!("{} {}", m.name, m.game).to_lowercase().contains(&query))
                    .collect();
                (kind, title, members)
            })
            .collect();
        let shown: usize = groups.iter().map(|g| g.2.len()).sum();
        if self.selected.as_ref().is_some_and(|id| !source.iter().any(|m| &m.id == id)) {
            self.selected = None;
        }
        let selected = self.selected.as_ref().and_then(|id| source.iter().find(|m| &m.id == id)).cloned();
        // Footer: the selection's actions (.context-bar) above the counts.
        let footer = 14.0 + if selected.is_some() { 8.0 + 37.0 } else { 0.0 };
        let list_height = (ui.available_height() - footer - 14.0).max(60.0);
        let mut activate = None;
        super::scroll(ui, egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, false]), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (kind, title, members) in &groups {
                let id = egui::Id::NULL.with(("studio-group", *kind));
                let open = group_header(ui, id, &page.tr(title), members.len(), "") || !query.is_empty();
                if !open {
                    if members.iter().any(|m| self.selected.as_ref() == Some(&m.id)) {
                        self.selected = None;
                    }
                    continue;
                }
                if members.is_empty() {
                    let first = self.filter == Filter::Visible && query.is_empty();
                    group_empty(ui, &page.tr(if first { super::empty_group(kind) } else { "No macros to show." }));
                }
                for m in members {
                    let state = if deleted {
                        "Deleted"
                    } else if m.hidden {
                        "Hidden"
                    } else if !m.enabled {
                        "Disabled"
                    } else {
                        ""
                    };
                    let count = m.steps.len();
                    let template = if count == 1 { "{count} action" } else { "{count} actions" };
                    let mut detail = gfn_core::i18n::format(&page.tr(template), &[("count", &count.to_string())]);
                    if !m.game.is_empty() {
                        detail = format!("{} · {detail}", m.game);
                    }
                    if !m.schedule.is_empty() {
                        detail = format!("{detail} · {}", gfn_core::i18n::format(&page.tr("daily {time}"), &[("time", &m.schedule)]));
                    }
                    let color = if state.is_empty() { TEXT } else { MUTED };
                    let is_selected = self.selected.as_ref() == Some(&m.id);
                    let mut response = super::row(ui, is_selected, &m.name, &detail, color);
                    if !state.is_empty() {
                        response = response.on_hover_text(page.tr(state));
                    }
                    if response.clicked() {
                        self.selected = Some(m.id.clone());
                    }
                    if response.double_clicked() {
                        activate = Some(m.id.clone());
                    }
                }
            }
        });
        if let Some(id) = activate {
            self.selected = Some(id);
            self.act(page, "edit");
        }
        let hidden = page.m.library.macros().iter().filter(|m| m.hidden).count();
        let deleted_count = page.m.library.trash().len();
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let summary = gfn_core::i18n::format(
                &page.tr("{shown} shown · {hidden} hidden · {deleted} deleted"),
                &[("shown", &shown.to_string()), ("hidden", &hidden.to_string()), ("deleted", &deleted_count.to_string())],
            );
            ui.label(RichText::new(summary).color(MUTED).size(11.0));
            if let Some(m) = &selected {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if deleted {
                        if icon_button(ui, "edit-undo", &page.tr("Restore"), true).clicked() {
                            self.act(page, "restore");
                        }
                        return;
                    }
                    let busy = page.m.busy;
                    if icon_button(ui, "document-edit", &page.tr("Edit"), true).clicked() {
                        self.act(page, "edit");
                    }
                    if icon_button(ui, "edit-copy", &page.tr("Duplicate"), true).clicked() {
                        self.act(page, "duplicate");
                    }
                    let (hide_icon, hide_tip) = if m.hidden { ("view-reveal", "Show macro") } else { ("view-conceal", "Hide macro") };
                    if icon_button(ui, hide_icon, &page.tr(hide_tip), true).clicked() {
                        self.act(page, "hide");
                    }
                    if icon_button_class(ui, "user-trash", &page.tr("Delete"), true, Some(DANGER_CLASS)).clicked() {
                        self.act(page, "delete");
                    }
                    let run_tip = if runs_now(page, m) { "Run now" } else { "Run on the next F9 in its game" };
                    if icon_button(ui, "media-playback-start", &page.tr(run_tip), !m.hidden && m.enabled && !busy).clicked() {
                        self.act(page, "queue");
                    }
                });
                ui.add_space(8.0);
                rule(ui);
            }
        });
    }

    /// The selection's actions, as macro_manager.act().
    fn act(&mut self, page: &mut Page, action: &str) {
        let Some(id) = self.selected.clone() else {
            self.say("Select a macro first.", false);
            return;
        };
        if self.filter == Filter::Deleted {
            if action == "restore" {
                match page.m.library.restore(&id) {
                    Ok(()) => {
                        self.selected = None;
                        self.say("Macro restored with auto login turned off.", false);
                        page.cmd(Command::LibraryChanged);
                    }
                    Err(error) => self.say(error.to_string(), true),
                }
            } else {
                self.say("Deleted macros can be restored. Switch to All macros to edit them.", false);
            }
            return;
        }
        let Some(m) = page.m.library.get(&id).cloned() else { return };
        let result = match action {
            "edit" => {
                self.open(page, Some(m), "");
                return;
            }
            "duplicate" => match page.m.library.duplicate(&id) {
                Ok(copy) => {
                    page.cmd(Command::LibraryChanged);
                    self.open(page, Some(copy), "");
                    return;
                }
                Err(error) => Err(error),
            },
            "hide" => page
                .m
                .library
                .hide(&id)
                .map(|_| if m.hidden { "Macro is visible again." } else { "Macro hidden from F9 and auto login." }),
            "delete" => page.m.library.delete(&id).map(|_| "Macro deleted. Restore it from Deleted macros if needed."),
            "queue" => {
                if m.hidden || !m.enabled {
                    self.say("Show and enable this macro before running it.", false);
                    return;
                }
                if runs_now(page, &m) {
                    page.cmd(Command::Run { id, full: false, account: None });
                } else {
                    page.cmd(Command::Queue(id));
                    page.cmd(Command::Close);
                }
                return;
            }
            _ => return,
        };
        match result {
            Ok(text) => {
                self.say(text, false);
                page.cmd(Command::LibraryChanged);
            }
            Err(error) => self.say(error.to_string(), true),
        }
    }

    /// Import or export the library (choose_file in the GTK app).
    fn files(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let Some(files) = self.files.as_mut() else { return };
        let exporting = files.exporting;
        // A file picked with Browse; the save dialog has already asked about replacing it.
        if let Some((chosen_export, path)) = page.m.chosen_file.take()
            && chosen_export == exporting
        {
            files.path = path.replace('\\', "/");
            files.overwrite |= exporting;
        }
        let selected = self.selected.as_ref().and_then(|id| page.m.library.get(id)).map(|m| (m.id.clone(), m.name.clone()));
        ui.label(RichText::new(page.tr(if exporting { "Export library" } else { "Import library" })).font(font(14.0, 600)).color(TEXT));
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.label(RichText::new(page.tr("File path")).color(MUTED).size(11.0));
        let browse_width = 92.0;
        let entry = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let entry = ui.add(egui::TextEdit::singleline(&mut files.path).desired_width(ui.available_width() - browse_width - 4.0));
                if ui.add_sized([browse_width, 30.0], egui::Button::new(page.tr("Browse…"))).clicked() {
                    page.cmd(Command::ChooseFile(exporting, files.path.clone()));
                }
                entry
            })
            .inner;
        let mut run = entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if exporting {
            ui.checkbox(&mut files.overwrite, page.tr("Overwrite an existing export file"));
            match &selected {
                Some((_, name)) => {
                    let text = gfn_core::i18n::format(&page.tr("Only the selected macro ({name})"), &[("name", name)]);
                    ui.checkbox(&mut files.only_selected, text);
                }
                None => files.only_selected = false,
            }
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (name, title) = if exporting { ("document-save-as", "Export") } else { ("document-open", "Import") };
            if ui.add(super::labeled(ui.ctx(), name, page.tr(title)).with_class(PRIMARY)).clicked() {
                run = true;
            }
        });
        muted(ui, page.tr(if exporting {
            "Saved accounts and passwords are not exported. Text typed by a Type text action is."
        } else {
            "Macros you already have are skipped. Imported login macros do not run on the first F9 until you turn that on."
        }));
        if !run {
            return;
        }
        let raw = files.path.trim().to_string();
        let path = match raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            Some(rest) => std::path::PathBuf::from(default_home()).join(rest),
            None => std::path::PathBuf::from(&raw),
        };
        let overwrite = files.overwrite;
        let only = if files.only_selected { selected.map(|(id, _)| id) } else { None };
        if !path.is_absolute() {
            return self.say("Enter an absolute file path or a path beginning with ~/.", true);
        }
        if exporting {
            if path.exists() && !overwrite {
                return self.say("File exists. Choose another path or enable overwrite.", true);
            }
            match page.m.library.export_file(&path, only.as_deref()) {
                Ok(()) => self.say("Macros exported without accounts or passwords.", false),
                Err(error) => self.say(error.to_string(), true),
            }
        } else {
            match page.m.library.import_file(&path) {
                Ok((count, skipped)) => {
                    let mut message = gfn_core::i18n::format(&page.tr("Imported {count} macros with auto login turned off."), &[("count", &count.to_string())]);
                    if count == 0 && skipped > 0 {
                        message = gfn_core::i18n::format(&page.tr("Nothing imported: all {count} are already in the library."), &[("count", &skipped.to_string())]);
                    } else if skipped > 0 {
                        message += " ";
                        message += &gfn_core::i18n::format(&page.tr("Skipped {count} already in the library."), &[("count", &skipped.to_string())]);
                    }
                    self.say(message, false);
                    if count > 0 {
                        page.cmd(Command::LibraryChanged);
                    }
                }
                Err(error) => self.say(error.to_string(), true),
            }
        }
    }

    // ----- editor -----

    /// The picker's "Record a macro for this game": a new normal macro, recording armed with
    /// the default options (quick_record in the GTK app).
    fn record_new(&mut self, page: &mut Page) {
        if self.draft.as_ref().is_some_and(Draft::unsaved) {
            self.say("Save or discard the macro you are editing first.", true);
            return;
        }
        self.accounts = None;
        self.files = None;
        self.tab = Tab::Library;
        self.open(page, None, "normal");
        if let Some(mut draft) = self.draft.take() {
            self.quick_record(page, &mut draft);
            self.draft = Some(draft);
        }
    }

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
        self.status.clear();
        if !m.account_key.is_empty() {
            match CredentialStore.get(&m.account_key) {
                Ok(value) => account = value,
                Err(_) => {
                    account.clear();
                    self.say("The saved account could not be read. Enter the account again.", true);
                }
            }
        }
        let games = page.m.library.game_options(&page.m.legacy.profiles);
        self.draft = Some(Draft::new(m, is_new, account, games));
    }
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

/// True when the popup was opened over this macro's game, so Run can play it at once.
fn runs_now(page: &Page, m: &Macro) -> bool {
    page.m.game.as_ref().is_some_and(|(window, _)| pattern::search(&m.title_re, &window.title))
}

fn default_home() -> String {
    std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default()
}

fn default_export_path() -> String {
    std::path::Path::new(&default_home()).join("macro-library.json").to_string_lossy().replace('\\', "/")
}

/// The last 100 runs, newest first: the name, then when · result · duration.
fn history(ui: &mut egui::Ui, page: &mut Page) {
    let entries = page.m.history.entries.clone();
    let help_height = 20.0;
    let list_height = (ui.available_height() - help_height - 8.0).max(60.0);
    super::scroll(ui, egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, false]), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if entries.is_empty() {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), list_height),
                egui::Layout::centered_and_justified(egui::Direction::TopDown),
                |ui| muted(ui, page.tr("No runs yet. Results will appear here.")),
            );
        }
        for entry in entries {
            let color = match entry.status.as_str() {
                "Failed" => DANGER,
                "Completed" => SUCCESS,
                _ => MUTED,
            };
            let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 53.0), egui::Sense::hover());
            let width = rect.width() - 24.0;
            let line = |job: egui::text::LayoutJob| {
                let mut job = job;
                job.wrap = egui::text::TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                ui.painter().layout_job(job)
            };
            let name = line(egui::text::LayoutJob::simple_singleline(entry.name.clone(), font(13.0, 700), TEXT));
            let elided = name.elided;
            let mut meta = egui::text::LayoutJob::default();
            let format = |color| egui::TextFormat { font_id: font(11.0, 400), color, ..Default::default() };
            meta.append(&format!("{} · ", super::local_time(entry.at)), 0.0, format(MUTED));
            meta.append(&page.tr(&entry.status), 0.0, format(color));
            meta.append(&format!(" · {:.1}s", entry.duration), 0.0, format(MUTED));
            let meta = line(meta);
            let top = rect.center().y - (name.size().y + meta.size().y) / 2.0;
            let name_height = name.size().y;
            ui.painter().galley(egui::pos2(rect.left() + 12.0, top), name, TEXT);
            ui.painter().galley(egui::pos2(rect.left() + 12.0, top + name_height), meta, MUTED);
            if elided {
                response.on_hover_text(&entry.name);
            }
        }
    });
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Max), |ui| {
        help(ui, &page.tr("Last 100 runs. Accounts and passwords are never logged."));
    });
}
