//! Settings: appearance, F9 behavior, anti-AFK, shortcuts and game detection. Changes save at once.

use std::collections::BTreeMap;

use eframe::egui::{self, RichText};
use egui::class::HasClasses as _;
use gfn_core::settings::{AFK_SCOPES, F9_SCOPES, REQUIRED_SHORTCUTS, SHORTCUT_ACTIONS, SIZES, default_shortcuts, shortcut_error, shortcut_label};
use serde_json::{Value, json};

use super::{
    DANGER, DANGER_CLASS, HOVER, MUTED, PRIMARY, Page, SELECTED, TEXT, Typed, bar_section, combo, field_label, fit_combo, font, help,
    icon_button, muted, section, switch, typed_key,
};
use crate::controller::Command;
use crate::model::CaptureOwner;

const SHORTCUT_TITLES: [(&str, &str); 4] =
    [("picker", "Open / stop macros"), ("vpn", "VPN on / off"), ("afk", "Anti-AFK on / off"), ("hotspot", "Toggle hotspot")];

const INFO: [(&str, &str); 11] = [
    ("Page animations", "Slides between pages in this popup. Off: pages switch instantly."),
    ("Widget size", "Size of this F9 popup. Compact suits small screens; Large shows more macros at once."),
    (
        "Open the picker",
        "When F9 opens this popup.\nAlways: in any app.\nGeForce NOW running: while GFN is open.\nGeForce NOW focused: only while the GFN window is selected.\nGFN game running: while a game is detected in GFN.",
    ),
    (
        "Run login macro on first F9",
        "The first F9 in each game session runs that game's login macro instead of opening this popup, and asks for the account if there are several. It runs only while the game is focused. Off: F9 always opens the popup.",
    ),
    (
        "Reopen picker after normal macros",
        "When a normal macro finishes successfully, this popup opens again so you can run the next one. Login macros do not reopen it. Each macro can choose for itself in Macro Studio.",
    ),
    (
        "Where anti-AFK works",
        "Anti-AFK moves the mouse slightly every 5 minutes, because GFN disconnects after about 8 idle minutes. It waits while you are playing.\nAlways: if GFN is behind other windows or on another virtual desktop, it switches there for about a second and back.\nOnly on the desktop you are using: switches to GFN only if it is on this virtual desktop.\nOnly while GFN is in front: never switches.",
    ),
    (
        "Show the game on Discord",
        "Your Discord status shows the game you play in GFN instead of GeForce NOW. Turn off Discord in GeForce NOW's own settings, or both appear. If you run another game inside a GFN game, choose it here or with the controller button in the F9 popup.",
    ),
    (
        "Show as",
        "As the game: uses the game's own Discord ID and icon, as if it ran on this PC. Nothing to set up, but the game must be on Discord's list.\nThrough your own Discord app: can show any name. You create a free app on Discord's website and enter its Application ID.",
    ),
    (
        "Use the chosen name in the F9 popup",
        "When you chose another game to show on Discord, the F9 popup title shows that name too, such as \"My mod macros\". Macros still belong to the GFN game.",
    ),
    (
        "Run macros without moving your mouse",
        "Experimental. Macros send their clicks and keys straight to the GFN window instead of moving your mouse, so you can keep using the mouse while one runs. The GFN window must stay open (not minimized). If the game ignores this input, turn it off.",
    ),
    (
        "Game detection",
        "GFN Flow remembers each GFN game it detects so you can choose it for macros. Delete a game you never want detected; it moves to the blacklist. Unblock and restore puts it back in the list; Remove only just lets it be detected again.",
    ),
];

#[derive(Default)]
pub struct State {
    vpn: super::vpn::State,
    discord: super::discord::Panel,
    cloud: super::cloud::Panel,
    remaps: super::remaps::Panel,
    target: Option<String>,
    status: String,
    notice: String,
    detected: Option<String>,
    blocked: Option<String>,
    games_status: String,
}

fn info(key: &str) -> &'static str {
    INFO.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("")
}

impl State {
    pub fn cancel_capture(&mut self) {
        self.target = None;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if icon_button(ui, "go-previous", &page.tr("Back"), true).clicked() {
                self.leave(page);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, "window-close", &page.tr("Close"), true).clicked() {
                    self.target = None;
                    page.cmd(Command::Close);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    super::heading(ui, page.tr("Settings"));
                });
            });
        });
        if self.target.is_none() && !self.discord.chooser.is_open() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.leave(page);
        }
        // The notice and "Saved automatically" sit under the scrolled content (pack_end).
        let footer = 24.0 + if self.notice.is_empty() { 0.0 } else { 26.0 };
        let size = egui::vec2(ui.available_width(), (ui.available_height() - footer - 12.0).max(60.0));
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            super::scroll(ui, egui::ScrollArea::vertical().auto_shrink([false, false]), |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                self.content(ui, page);
            });
        });
        if !self.notice.is_empty() {
            ui.label(RichText::new(page.tr(&self.notice)).color(DANGER).size(11.0));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            help(ui, &page.tr("Saved automatically"));
        });
    }

    fn content(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        section(ui, page.tr("Appearance"));
        self.row(ui, page, "Language", |ui, page, state| {
            let current = page.m.settings.str("language").to_string();
            let options = [("en", "English"), ("ko", "한국어")];
            let titles: Vec<String> = options.iter().map(|(_, t)| t.to_string()).collect();
            let selected = options.iter().find(|(v, _)| *v == current).map(|(_, t)| *t).unwrap_or("English");
            let mut choice = current.clone();
            fit_combo(ui, "settings-language", selected, &titles).show_ui(ui, |ui| {
                for (value, title) in options {
                    ui.selectable_value(&mut choice, value.to_string(), title);
                }
            });
            if choice != current {
                state.change(page, "language", json!(choice));
            }
        });
        self.toggle(ui, page, "Page animations", "animations");
        self.row(ui, page, "Widget size", |ui, page, state| {
            let current = page.m.settings.str("size").to_string();
            let titles: Vec<String> = SIZES.iter().map(|(v, _)| page.tr(&capitalize(v))).collect();
            let selected = SIZES.iter().position(|(v, _)| *v == current).map(|i| titles[i].clone()).unwrap_or_default();
            let mut choice = current.clone();
            fit_combo(ui, "settings-size", &selected, &titles).show_ui(ui, |ui| {
                for ((value, _), title) in SIZES.iter().zip(&titles) {
                    ui.selectable_value(&mut choice, value.to_string(), title);
                }
            });
            if choice != current {
                state.change(page, "size", json!(choice));
            }
        });
        bar_section(ui, &page.tr("F9 behavior"), None);
        self.choice(ui, page, "Open the picker", "f9_scope", &F9_SCOPES);
        self.toggle(ui, page, "Run login macro on first F9", "first_f9");
        self.toggle(ui, page, "Reopen picker after normal macros", "reopen_after_macro");
        bar_section(ui, &page.tr("Anti-AFK"), None);
        self.choice(ui, page, "Where anti-AFK works", "afk_scope", &AFK_SCOPES);
        muted(ui, page.tr("This does not turn anti-AFK on. Use the mouse button at the bottom of the F9 popup."));
        bar_section(ui, &page.tr("Game detection"), Some(&page.tr(info("Game detection"))));
        self.games(ui, page);
        bar_section(ui, &page.tr("Discord"), None);
        self.toggle(ui, page, "Show the game on Discord", "discord");
        if page.m.settings.bool("discord") {
            self.discord.ui(ui, page);
            self.choice(ui, page, "Show as", "discord_app", &gfn_core::discord::APPS);
            self.discord.own_app(ui, page);
            self.toggle(ui, page, "Use the chosen name in the F9 popup", "discord_popup_name");
        }
        bar_section(ui, &page.tr("Cloud save"), Some(&page.tr(super::cloud::INFO[0].1)));
        self.cloud.ui(ui, page);
        self.vpn.ui(ui, page);
        self.shortcuts(ui, page);
        bar_section(ui, &page.tr("Input replacements"), Some(&page.tr(super::remaps::INFO)));
        self.remaps.ui(ui, page);
        bar_section(ui, &page.tr("Experimental"), None);
        self.toggle(ui, page, "Run macros without moving your mouse", "background_input");
    }

    fn leave(&mut self, page: &mut Page) {
        self.target = None;
        page.cmd(Command::Capture(None));
        page.cmd(Command::Show(page.m.settings_return));
    }

    /// A settings row: the title (with its (i) when explained) on the left, the control on the right.
    fn row(&mut self, ui: &mut egui::Ui, page: &mut Page, title: &str, control: impl FnOnce(&mut egui::Ui, &mut Page, &mut Self)) {
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.label(RichText::new(page.tr(title)).size(13.0).color(TEXT));
            let detail = info(title);
            if !detail.is_empty() {
                help(ui, &page.tr(detail));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| control(ui, page, self));
        });
    }

    fn toggle(&mut self, ui: &mut egui::Ui, page: &mut Page, title: &str, key: &str) {
        self.row(ui, page, title, |ui, page, state| {
            let mut on = page.m.settings.bool(key);
            if switch(ui, &mut on).changed() {
                state.change(page, key, json!(on));
            }
        });
    }

    /// A vertical row: the title above a full-width combo of the choices.
    fn choice(&mut self, ui: &mut egui::Ui, page: &mut Page, title: &str, key: &str, options: &[(&str, &str)]) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.label(RichText::new(page.tr(title)).size(13.0).color(TEXT));
                help(ui, &page.tr(info(title)));
            });
            let current = page.m.settings.str(key).to_string();
            let selected = options.iter().find(|(v, _)| *v == current).map(|(_, l)| page.tr(l)).unwrap_or_default();
            let mut choice = current.clone();
            combo(("settings-choice", key), selected, ui.available_width()).show_ui(ui, |ui| {
                for (value, label) in options {
                    ui.selectable_value(&mut choice, value.to_string(), page.tr(label));
                }
            });
            if choice != current {
                self.change(page, key, json!(choice));
            }
        });
    }

    fn change(&mut self, page: &mut Page, key: &str, value: Value) {
        match page.m.settings.set(key, value) {
            Ok(()) => {
                self.notice.clear();
                page.cmd(Command::SettingsChanged);
            }
            Err(_) => self.notice = "Unable to save settings.".into(),
        }
    }

    // ----- shortcuts -----

    fn shortcuts(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.add_space(4.0);
        bar_section(
            ui,
            &page.tr("Shortcuts"),
            Some(&page.tr("Global keys that work in any app, including GFN.\nOpen / stop macros: opens this popup or stops a running macro.\nVPN on / off: connects or disconnects the VPN.\nAnti-AFK on / off: starts or stops anti-AFK.\nToggle hotspot: turns Windows Mobile Hotspot on or off.\nClear a key to leave it unassigned; Open / stop macros always needs one. Macros can have their own keys in Macro Studio.\nMouse4 is the back side button and Mouse5 the forward one. A side button used here no longer goes back or forward in other apps.")),
        );
        // A key arrives either from the window (unregistered keys) or from the global hotkey
        // layer while capturing (keys this app has registered).
        if let Some(target) = self.target.clone() {
            if let Some(chord) = page.m.captured.take() {
                self.capture(page, &target, chord);
            } else if let Some(typed) = typed_key(ui) {
                match typed {
                    Typed::Chord(chord) => self.capture(page, &target, chord),
                    Typed::Cancel => self.stop(page),
                    Typed::Clear => {
                        if REQUIRED_SHORTCUTS.contains(&target.as_str()) {
                            self.status = "Open / stop macros always needs a shortcut.".into();
                        } else {
                            self.save(page, &target, String::new());
                        }
                    }
                    Typed::Other => self.status = "Use F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift. Esc cancels.".into(),
                }
            }
        }
        for (action, title) in SHORTCUT_TITLES {
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.label(RichText::new(page.tr(title)).size(13.0).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let key = page.m.shortcut_name(action);
                    if !REQUIRED_SHORTCUTS.contains(&action) && icon_button(ui, "edit-clear", &page.tr("Clear shortcut"), !key.is_empty()).clicked() {
                        self.target = Some(action.to_string());
                        self.save(page, action, String::new());
                    }
                    let waiting = self.target.as_deref() == Some(action);
                    let label = if waiting {
                        page.tr("Press a key…")
                    } else if key.is_empty() {
                        page.tr("Not set")
                    } else {
                        key
                    };
                    let button = egui::Button::new(RichText::new(label).font(font(13.0, 600))).min_size(egui::vec2(90.0, 28.0)).selected(waiting);
                    if ui.add(button).clicked() {
                        if waiting {
                            self.stop(page);
                        } else {
                            self.target = Some(action.to_string());
                            self.status = "Use F1–F12 or a mouse side button, with optional Ctrl, Alt or Shift. Esc cancels.".into();
                            page.cmd(Command::Capture(Some(CaptureOwner::Settings(action.to_string()))));
                        }
                    }
                });
            });
        }
        muted(ui, page.tr("Select a shortcut, then press the new key or mouse side button. Backspace clears it."));
        let warning = if page.m.startup_warning && self.status.is_empty() {
            "Saved shortcuts were unavailable at startup. Check the current shortcuts.".to_string()
        } else {
            self.status.clone()
        };
        if !warning.is_empty() {
            muted(ui, page.tr(&warning));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if ui.button(page.tr("Restore default shortcuts")).clicked() {
                self.apply(page, default_shortcuts());
            }
        });
    }

    fn stop(&mut self, page: &mut Page) {
        self.target = None;
        self.status.clear();
        page.cmd(Command::Capture(None));
    }

    fn capture(&mut self, page: &mut Page, target: &str, chord: (u32, u32)) {
        let candidate = shortcut_label(chord).unwrap_or_default();
        if let Some(error) = shortcut_error(target, &candidate) {
            self.status = error.into();
            return;
        }
        let taken = SHORTCUT_ACTIONS.iter().any(|(action, _)| *action != target && page.m.shortcut_name(action) == candidate);
        if taken {
            self.status = "Choose a different shortcut for each action.".into();
            return;
        }
        if let Some(m) = page.m.library.macro_using(&candidate) {
            self.status = gfn_core::i18n::format(
                &page.tr("Macro \"{name}\" already uses that key. Clear it in Macro Studio first."),
                &[("name", &m.name)],
            );
            return;
        }
        self.save(page, target, candidate);
    }

    fn save(&mut self, page: &mut Page, action: &str, label: String) {
        let mut shortcuts: BTreeMap<String, String> =
            SHORTCUT_ACTIONS.iter().map(|(a, _)| (a.to_string(), page.m.shortcut_name(a))).collect();
        shortcuts.insert(action.to_string(), label);
        self.apply(page, shortcuts);
    }

    fn apply(&mut self, page: &mut Page, shortcuts: BTreeMap<String, String>) {
        if let Err(error) = page.m.settings.set_shortcuts(&shortcuts) {
            self.status = error.to_string();
            return;
        }
        page.m.startup_warning = false;
        page.cmd(Command::SetShortcuts(shortcuts));
        self.stop(page);
    }

    // ----- game detection -----

    fn games(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let names = |games: &[gfn_core::library::GameEntry]| {
            let mut names: Vec<String> = games.iter().map(|g| g.name.clone()).collect();
            names.sort_by_key(|n| n.to_lowercase());
            names.dedup_by_key(|n| n.to_lowercase());
            names
        };
        let detected = names(page.m.library.games());
        let blocked = names(page.m.library.blacklist());
        let idle = !page.m.busy;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            field_label(ui, page.tr("Detected games"));
            list(ui, "detected", &detected, &mut self.detected, &page.tr("No detected games."));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let button = egui::Button::new(page.tr("Delete detected game")).with_class(DANGER_CLASS);
                if ui
                    .add_enabled(idle && self.detected.is_some(), button)
                    .on_hover_text(page.tr("Remove the game from detection and add it to the blacklist."))
                    .clicked()
                    && let Some(name) = self.detected.take()
                {
                    self.games_status = match page.m.library.move_game(&name, false, false) {
                        Ok(()) => "Game added to the blacklist.".into(),
                        Err(error) => error.to_string(),
                    };
                    page.cmd(Command::LibraryChanged);
                }
            });
            field_label(ui, page.tr("Blacklist"));
            list(ui, "blocked", &blocked, &mut self.blocked, &page.tr("The blacklist is empty."));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let mut pressed = None;
                let forget = ui
                    .add_enabled(idle && self.blocked.is_some(), egui::Button::new(page.tr("Remove only")))
                    .on_hover_text(page.tr("Remove from the blacklist without restoring. Future detection is allowed."));
                if forget.clicked() {
                    pressed = Some(false);
                }
                if ui.add_enabled(idle && self.blocked.is_some(), egui::Button::new(page.tr("Unblock and restore")).with_class(PRIMARY)).clicked() {
                    pressed = Some(true);
                }
                if let Some(restore) = pressed
                    && let Some(name) = self.blocked.take()
                {
                    self.games_status = match page.m.library.move_game(&name, true, restore) {
                        Ok(()) if restore => "Game restored.".into(),
                        Ok(()) => "Game removed from the blacklist.".into(),
                        Err(error) => error.to_string(),
                    };
                    page.cmd(Command::LibraryChanged);
                }
            });
            if !self.games_status.is_empty() {
                muted(ui, page.tr(&self.games_status));
            }
        });
    }
}

/// A game list (ListBox.macro-list in a 56–150 px scroller): one name per row, or its placeholder.
fn list(ui: &mut egui::Ui, id: &str, names: &[String], selected: &mut Option<String>, empty: &str) {
    let height = (names.len().max(1) as f32 * 34.0).clamp(56.0, 150.0);
    egui::ScrollArea::vertical().id_salt(id).min_scrolled_height(height).max_height(150.0).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if names.is_empty() {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), egui::Sense::hover());
            ui.painter().text(egui::pos2(rect.left() + 20.0, rect.top() + 18.0), egui::Align2::LEFT_CENTER, empty, egui::FontId::proportional(12.0), MUTED);
            return;
        }
        for name in names {
            let on = selected.as_ref() == Some(name);
            let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
            if on {
                ui.painter().rect_filled(rect, 0, SELECTED);
            } else if response.hovered() {
                ui.painter().rect_filled(rect, 5, HOVER);
            }
            let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), font(14.0, 600), TEXT);
            job.wrap = egui::text::TextWrapping { max_width: rect.width() - 32.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let galley = ui.painter().layout_job(job);
            let elided = galley.elided;
            ui.painter().galley(egui::pos2(rect.left() + 20.0, rect.center().y - galley.size().y / 2.0), galley, TEXT);
            if response.clicked() {
                *selected = if on { None } else { Some(name.clone()) };
            }
            if elided {
                response.on_hover_text(name);
            }
        }
    });
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}
