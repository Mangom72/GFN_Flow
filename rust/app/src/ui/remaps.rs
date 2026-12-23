//! Settings → Input replacements: a key or a mouse side button acts as another input in GFN.

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use gfn_core::remap::{self, MOUSE, Remap};
use gfn_core::settings::shortcut_chord;
use serde_json::to_value;

use super::{DANGER, LINE, MUTED, Page, TEXT, combo, field_label, font, icon_button, labeled, muted, rule, switch};
use crate::controller::Command;
use crate::model::CaptureOwner;

pub const INFO: &str = "While a GFN game is in front, a key or mouse side button acts as another key, key combination or mouse button. It stays pressed for as long as you hold it. Other apps are not affected, and nothing is replaced while a macro runs or records. It also works while you type in the game's chat, so turn it off there if it gets in the way.";

#[derive(Default)]
pub struct Panel {
    /// The field that waits for an input: entry, and whether it is the replaced input.
    waiting: Option<(usize, bool, Instant)>,
    /// The entry whose list of replacements is open; a key pressed meanwhile is taken too.
    open: Option<usize>,
    status: String,
}

/// A key that reached the window itself, with its modifiers ("key:Ctrl+Q").
fn typed_input(ctx: &egui::Context) -> Option<String> {
    let (key, modifiers) = ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } => Some((physical_key.unwrap_or(*key).name(), *modifiers)),
            // egui turns these three combinations into events of their own.
            egui::Event::Copy => Some(("C", egui::Modifiers::CTRL)),
            egui::Event::Cut => Some(("X", egui::Modifiers::CTRL)),
            egui::Event::Paste(_) => Some(("V", egui::Modifiers::CTRL)),
            _ => None,
        })
    })?;
    let name = match key {
        "Backtick" => "Grave",
        "OpenBracket" => "LeftBrace",
        "CloseBracket" => "RightBrace",
        "Quote" => "Apostrophe",
        "Period" => "Dot",
        "Equals" => "Equal",
        name => name,
    };
    let held = [(modifiers.ctrl, "Ctrl"), (modifiers.shift, "Shift"), (modifiers.alt, "Alt")];
    let chord: Vec<&str> = held.iter().filter(|(on, _)| *on).map(|(_, name)| *name).chain([name]).collect();
    let codes = gfn_core::keys::key_codes(&chord.join("+")).ok()?;
    Some(remap::key_text(&codes))
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let saved = remap::read(page.m.settings.get("remaps"));
        let mut list = saved.clone();
        self.take_input(ui.ctx(), page, &mut list);
        let games = page.m.library.game_options(&page.m.profiles);
        let app: Vec<_> = page.m.app_shortcuts().iter().filter_map(|l| shortcut_chord(l)).collect();
        let macros: Vec<_> = page
            .m
            .library
            .macros()
            .iter()
            .filter(|m| m.enabled && !m.hidden)
            .filter_map(|m| shortcut_chord(&m.shortcut))
            .collect();
        if list.is_empty() {
            muted(ui, page.tr("None yet. For example, a side button can press E or Ctrl+C."));
        }
        let mut removed = None;
        for index in 0..list.len() {
            if index > 0 {
                rule(ui);
            }
            ui.push_id(("remap", index), |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if self.inputs(ui, page, index, &mut list[index]) {
                    removed = Some(index);
                }
                Self::game(ui, page, &mut list[index], &games);
                ui.horizontal(|ui| {
                    ui.set_min_height(28.0);
                    ui.label(RichText::new(page.tr("Open the window afterwards")).size(13.0).color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        switch(ui, &mut list[index].show_window);
                    });
                });
                if let Some(problem) = remap::problem(&list, index, &app, &macros) {
                    ui.add(egui::Label::new(RichText::new(page.tr(problem)).color(DANGER).size(11.0)).wrap());
                }
            });
        }
        if let Some(index) = removed {
            list.remove(index);
            self.open = None;
            self.stop(page);
        }
        if !self.status.is_empty() {
            muted(ui, page.tr(&self.status));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let add = labeled(ui.ctx(), "list-add", page.tr("Add a replacement"));
            if ui.add_enabled(list.len() < remap::MAX, add).clicked() {
                list.push(Remap::default());
            }
        });
        if list != saved {
            self.save(page, &list);
        }
    }

    /// The input the hooks caught for the waiting field.
    fn take_input(&mut self, ctx: &egui::Context, page: &mut Page, list: &mut [Remap]) {
        let Some((index, source, since)) = self.waiting else { return };
        // The hook takes the keys before any window gets them; one it missed arrives here.
        if let Some(input) = page.m.captured_input.take().or_else(|| typed_input(ctx)) {
            self.stop(page);
            if self.open.is_some() {
                egui::Popup::close_all(ctx);
            }
            let Some(entry) = list.get_mut(index) else { return };
            if !source {
                entry.to = input;
                return;
            }
            let chosen = Remap { from: input, ..Remap::default() };
            if chosen.source().is_some() {
                entry.from = chosen.from;
            } else {
                self.status = "Only one key or side button can be replaced, without a combination.".into();
            }
        } else if page.m.capture != Some(CaptureOwner::Remap) && since.elapsed() > Duration::from_millis(500) {
            self.waiting = None; // The popup was hidden meanwhile.
            self.status.clear();
        }
    }

    /// On/off, the replaced input, what it becomes, and delete (true when clicked).
    fn inputs(&mut self, ui: &mut egui::Ui, page: &mut Page, index: usize, entry: &mut Remap) -> bool {
        let mut delete = false;
        let shown = |page: &Page, text: &str, waiting: bool| {
            if waiting {
                page.tr("Press a key…")
            } else if text.is_empty() {
                page.tr("Not set")
            } else if text.starts_with("button:") {
                page.tr(&remap::title(text))
            } else {
                remap::title(text)
            }
        };
        let waits = |state: &Self, source: bool| state.waiting.is_some_and(|(i, s, _)| (i, s) == (index, source));
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            switch(ui, &mut entry.enabled).on_hover_text(page.tr("Enabled"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                delete = icon_button(ui, "user-trash", &page.tr("Delete this replacement"), true).clicked();
                let half = ((ui.available_width() - 28.0) / 2.0).max(80.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let waiting = waits(self, true);
                    let text = RichText::new(shown(page, &entry.from, waiting)).font(font(13.0, 600));
                    let button = egui::Button::new(text)
                        .min_size(egui::vec2(half, 30.0))
                        .stroke(egui::Stroke::new(1.0, LINE))
                        .selected(waiting)
                        .truncate();
                    if ui.add_sized([half, 30.0], button).on_hover_text(page.tr("The key or side button to replace")).clicked() {
                        if waiting { self.stop(page) } else { self.wait(page, index, true) }
                    }
                    ui.label(RichText::new("→").color(MUTED).size(13.0));
                    let waiting = waits(self, false);
                    let mut choice = None;
                    let list = combo("to", shown(page, &entry.to, waiting), half).truncate().show_ui(ui, |ui| {
                        if ui.selectable_label(waiting, page.tr("Press a key or combination…")).clicked() {
                            choice = Some(None);
                        }
                        for (button, name) in MOUSE {
                            let value = remap::button_text(button);
                            if ui.selectable_label(entry.to == value, page.tr(name)).clicked() {
                                choice = Some(Some(value));
                            }
                        }
                    });
                    if list.inner.is_some() {
                        if self.open != Some(index) {
                            self.open = Some(index);
                            self.wait(page, index, false);
                        }
                    } else if self.open == Some(index) {
                        self.open = None; // Closed without a choice.
                        if waits(self, false) {
                            self.stop(page);
                        }
                    }
                    match choice {
                        Some(None) => {
                            self.open = None;
                            self.wait(page, index, false);
                        }
                        Some(Some(value)) => {
                            entry.to = value;
                            if self.waiting.is_some() {
                                self.stop(page);
                            }
                        }
                        None => {}
                    }
                });
            });
        });
        delete
    }

    fn game(ui: &mut egui::Ui, page: &Page, entry: &mut Remap, games: &[(String, String)]) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            field_label(ui, page.tr("Game"));
            let every = page.tr("Every GFN game");
            let selected = if entry.title_re.is_empty() {
                every.clone()
            } else {
                games.iter().find(|(_, p)| *p == entry.title_re).map(|(n, _)| n.clone()).unwrap_or_else(|| entry.game.clone())
            };
            combo("game", selected, ui.available_width()).show_ui(ui, |ui| {
                if ui.selectable_label(entry.title_re.is_empty(), every).clicked() {
                    (entry.game, entry.title_re) = Default::default();
                }
                for (name, pattern) in games {
                    if ui.selectable_label(entry.title_re == *pattern, name).clicked() {
                        (entry.game, entry.title_re) = (name.clone(), pattern.clone());
                    }
                }
            });
        });
    }

    fn wait(&mut self, page: &mut Page, index: usize, source: bool) {
        self.waiting = Some((index, source, Instant::now()));
        self.status = if source { "Press the key or side button to replace. Click again to cancel." } else { "Press the key or combination it becomes." }.into();
        page.cmd(Command::Capture(Some(CaptureOwner::Remap)));
    }

    fn stop(&mut self, page: &mut Page) {
        self.status.clear();
        if self.waiting.take().is_some() {
            page.cmd(Command::Capture(None));
        }
    }

    fn save(&mut self, page: &mut Page, list: &[Remap]) {
        let saved = to_value(list).map_err(gfn_core::Error::from).and_then(|value| page.m.settings.set("remaps", value));
        match saved {
            Ok(()) => page.cmd(Command::SettingsChanged),
            Err(_) => self.status = "Unable to save settings.".into(),
        }
    }
}
