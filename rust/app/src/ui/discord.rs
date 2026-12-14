//! Discord status: the card that chooses which game to show, and its part of Settings.

use eframe::egui::{self, RichText};
use gfn_core::discord::{self, Choice, Chosen};
use gfn_core::i18n::format;
use serde_json::json;

use super::{DANGER, DANGER_CLASS, LINE, Page, SURFACE, TEXT, field_label, icon, icon_button, muted, section};
use crate::controller::Command;

const RESULTS: usize = 12;
const APPS_URL: &str = "https://discord.com/developers/applications";

/// What Discord shows now, or why it shows nothing.
pub fn status_text(page: &Page) -> String {
    let panel = &page.m.discord;
    if panel.shown.is_empty() {
        page.tr(panel.status)
    } else {
        format(&page.tr("Shown on Discord: {name}"), &[("name", &panel.shown)])
    }
}

#[derive(Default)]
pub struct Chooser {
    title: Option<String>,
    search: String,
    /// The last search and what it found.
    found: (String, Vec<Chosen>),
    error: String,
    focus: bool,
}

impl Chooser {
    pub fn is_open(&self) -> bool {
        self.title.is_some()
    }

    pub fn open(&mut self, title: String) {
        *self = Chooser { title: Some(title), focus: true, ..Default::default() };
    }

    fn pick(&mut self, page: &mut Page, title: &str, choice: &Choice) {
        match discord::choose(&mut page.m.settings, title, choice) {
            Ok(()) => {
                self.title = None;
                page.cmd(Command::SettingsChanged);
            }
            Err(_) => self.error = "Unable to save settings.".into(),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let Some(title) = self.title.clone() else { return };
        let area = ui.ctx().content_rect();
        let width = (area.width() - 48.0).min(400.0);
        let frame = egui::Frame::new().fill(SURFACE).stroke(egui::Stroke::new(1.0, LINE)).corner_radius(8).inner_margin(egui::Margin::same(14));
        let modal = egui::Modal::new(egui::Id::NULL.with("discord-chooser"))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(178))
            .show(ui.ctx(), |ui| {
                ui.set_width(width - 30.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                let mut close = false;
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = icon_button(ui, "window-close", &page.tr("Close"), true).clicked();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| section(ui, page.tr("Game to show on Discord")));
                    });
                });
                let game = gfn_core::detection::game_name(&title);
                muted(ui, format(&page.tr("Playing another game inside {game}? Choose it here. Your choice is remembered for {game}."), &[("game", &game)]));
                let entry = egui::TextEdit::singleline(&mut self.search)
                    .hint_text(page.tr("Search a game, or paste its ID"))
                    .prefix(icon(ui.ctx(), "system-search"))
                    .char_limit(100)
                    .desired_width(f32::INFINITY);
                let response = ui.add(entry);
                if std::mem::take(&mut self.focus) {
                    response.request_focus();
                }
                let height = (area.height() - 220.0).max(120.0);
                let picked = egui::ScrollArea::vertical()
                    .id_salt("discord-games")
                    .min_scrolled_height(height)
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| self.rows(ui, page, &title, &game))
                    .inner;
                if !self.error.is_empty() {
                    ui.label(RichText::new(page.tr(&self.error)).color(DANGER).size(11.0));
                }
                (close, picked)
            });
        let dismissed = modal.should_close();
        let (close, picked) = modal.inner;
        if let Some(choice) = picked {
            self.pick(page, &title, &choice);
        } else if close || dismissed {
            self.title = None;
        }
    }

    /// The choices: what was found while searching, else automatic, recent games and hidden.
    fn rows(&mut self, ui: &mut egui::Ui, page: &mut Page, title: &str, game: &str) -> Option<Choice> {
        ui.spacing_mut().item_spacing.y = 0.0;
        let current = discord::choice(&page.m.settings, title);
        let mut picked = None;
        let mut row = |ui: &mut egui::Ui, choice: Choice, name: &str, detail: &str| {
            if super::row(ui, current == choice, name, detail, TEXT).clicked() {
                picked = Some(choice);
            }
        };
        let query = self.search.trim().to_string();
        if query.is_empty() {
            row(ui, Choice::Auto, &page.tr("Automatic"), &format(&page.tr("The game GFN runs: {game}"), &[("game", game)]));
            let mut games = discord::recent(&page.m.settings);
            if let Choice::Game(chosen) = &current
                && !games.contains(chosen)
            {
                games.insert(0, chosen.clone());
            }
            for chosen in games {
                let detail = detail(page, &chosen);
                row(ui, Choice::Game(chosen.clone()), &chosen.name, &detail);
            }
            row(ui, Choice::Hidden, &page.tr("Do not show"), &page.tr("Hide this game from Discord"));
            return picked;
        }
        let Some(catalog) = page.m.discord.catalog.clone() else {
            muted(ui, status_text(page));
            return None;
        };
        if self.found.0 != query {
            let games = catalog.search(&query, RESULTS).into_iter().map(|g| Chosen { name: g.name.clone(), id: g.id.clone() }).collect();
            self.found = (query.clone(), games);
        }
        for chosen in &self.found.1 {
            row(ui, Choice::Game(chosen.clone()), &chosen.name, &detail(page, chosen));
        }
        if !discord::own_app(&page.m.settings).is_empty() && !discord::is_id(&query) {
            let name = format(&page.tr("Use \"{name}\" as typed"), &[("name", &query)]);
            row(ui, Choice::Game(Chosen { name: query, id: String::new() }), &name, &page.tr("Shown through your Discord app"));
        } else if self.found.1.is_empty() {
            muted(ui, page.tr("No game found. Try its English name. To show any name, choose Through your own Discord app in Settings."));
        }
        picked
    }
}

fn detail(page: &Page, chosen: &Chosen) -> String {
    if chosen.id.is_empty() { page.tr("Shown through your Discord app") } else { format!("ID {}", chosen.id) }
}

/// The rest of the Discord part of Settings, below its switch.
#[derive(Default)]
pub struct Panel {
    /// The Application ID as typed, while it differs from the saved one.
    typed: Option<String>,
    pub chooser: Chooser,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            muted(ui, status_text(page));
            if !page.m.discord.shown.is_empty() {
                muted(ui, page.tr("If GeForce NOW also appears, turn off Discord in GeForce NOW's settings."));
            }
            let title = page.m.discord.title.clone();
            if ui
                .add_enabled(!title.is_empty(), egui::Button::new(page.tr("Choose the game to show…")))
                .on_disabled_hover_text(page.tr("Open a GFN game first."))
                .clicked()
            {
                self.chooser.open(title);
            }
            let saved = discord::saved(&page.m.settings);
            if saved.is_empty() {
                return;
            }
            field_label(ui, page.tr("Saved for GFN games"));
            for (title, choice) in saved {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if super::icon_button_class(ui, "user-trash", &page.tr("Show this game automatically again"), true, Some(DANGER_CLASS)).clicked()
                            && discord::choose(&mut page.m.settings, &title, &Choice::Auto).is_ok()
                        {
                            page.cmd(Command::SettingsChanged);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let shown = match &choice {
                                Choice::Game(game) => game.name.clone(),
                                _ => page.tr("Do not show"),
                            };
                            let text = format!("{} → {shown}", gfn_core::detection::game_name(&title));
                            ui.add(egui::Label::new(RichText::new(text).size(13.0).color(TEXT)).truncate());
                        });
                    });
                });
            }
        });
        self.chooser.ui(ui, page);
    }

    /// The user's own Discord application, asked for only when it is used.
    pub fn own_app(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let saved = page.m.settings.str("discord_app_id").to_string();
        if saved.is_empty() && page.m.settings.str("discord_app") != "gfnflow" {
            return;
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            field_label(ui, page.tr("Application ID of your Discord app"));
            let mut text = self.typed.clone().unwrap_or_else(|| saved.clone());
            let entry = egui::TextEdit::singleline(&mut text).hint_text(page.tr("17 to 20 digits")).char_limit(20).desired_width(f32::INFINITY);
            if ui.add(entry).changed() {
                let value = text.trim().to_string();
                self.typed = Some(text);
                if (value.is_empty() || discord::is_id(&value)) && value != saved && page.m.settings.set("discord_app_id", json!(value)).is_ok() {
                    self.typed = None;
                    page.cmd(Command::SettingsChanged);
                }
            }
            if self.typed.as_ref().is_some_and(|t| !t.trim().is_empty() && !discord::is_id(t.trim())) {
                ui.label(RichText::new(page.tr("An Application ID has 17 to 20 digits.")).color(DANGER).size(11.0));
            }
            muted(ui, page.tr("On Discord's website, select New Application, enter a name, then copy the Application ID. Never enter a token or Client Secret here."));
            if ui.button(page.tr("Open Discord's app page")).on_hover_text(APPS_URL).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(APPS_URL));
            }
        });
    }
}
