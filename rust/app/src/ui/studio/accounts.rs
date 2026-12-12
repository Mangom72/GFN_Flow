//! Login accounts of an existing login macro (ui_login_credentials.py), opened from the editor's
//! "Manage login accounts".

use eframe::egui::{self, RichText};
use egui::class::HasClasses as _;
use gfn_core::library::{MAX_EXTRA_ACCOUNTS, Macro, PRIMARY_ACCOUNT};
use gfn_windows::credentials::CredentialStore;

use super::super::{PRIMARY, Page, TEXT, combo, field_label, font, muted};
use super::State;

pub(super) struct Accounts {
    target: String,
    profile: String,
    adding: bool,
    confirm_remove: bool,
    alias: String,
    account: String,
    password: String,
    loaded: bool,
}

impl Accounts {
    pub fn open(page: &Page, m: &Macro) -> Self {
        let mut accounts = Accounts {
            target: m.id.clone(),
            profile: PRIMARY_ACCOUNT.into(),
            adding: false,
            confirm_remove: false,
            alias: String::new(),
            account: String::new(),
            password: String::new(),
            loaded: false,
        };
        accounts.load(page);
        accounts
    }

    /// Fill the fields for the chosen macro and profile (load()).
    fn load(&mut self, page: &Page) {
        self.confirm_remove = false;
        self.password.clear();
        self.loaded = true;
        let Some(m) = page.m.library.get(&self.target) else {
            self.account.clear();
            return;
        };
        if !page.m.library.login_choices(m).iter().any(|(id, _)| *id == self.profile) {
            self.profile = PRIMARY_ACCOUNT.into();
        }
        let entry = m.login_accounts.iter().find(|e| e.id == self.profile);
        self.alias = entry.filter(|_| !self.adding).map(|e| e.label.clone()).unwrap_or_default();
        self.account = if self.adding {
            String::new()
        } else {
            let id = (self.profile != PRIMARY_ACCOUNT).then_some(self.profile.as_str());
            page.m.library.resolved_profile(&CredentialStore, m, true, id).map(|p| p.user).unwrap_or_default()
        };
    }
}

impl State {
    pub(super) fn accounts_page(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let Some(mut accounts) = self.accounts.take() else { return };
        let mut keep = !std::mem::take(&mut self.back);
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            keep = false;
        }
        ui.label(RichText::new(page.tr("Login accounts")).font(font(14.0, 600)).color(TEXT));
        let width = ui.available_width();
        let busy = page.m.busy;
        let logins: Vec<(String, String)> = page
            .m
            .library
            .macros()
            .iter()
            .filter(|m| m.is_login())
            .map(|m| {
                let (name, game) = (m.name.to_lowercase(), m.game.to_lowercase());
                let includes_game = name == game || name.starts_with(&format!("{game} "));
                (m.id.clone(), if includes_game { m.name.clone() } else { format!("{} · {}", m.game, m.name) })
            })
            .collect();
        let size = egui::vec2(width, (ui.available_height() - 36.0).max(60.0));
        let mut save = false;
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            super::super::scroll(ui, egui::ScrollArea::vertical().auto_shrink([false, false]), |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let Some(m) = page.m.library.get(&accounts.target).cloned() else {
                    muted(ui, page.tr("Create a login macro in the Library first."));
                    return;
                };
                field_label(ui, page.tr("Login macro"));
                let current = logins.iter().find(|(id, _)| *id == accounts.target).map(|(_, l)| l.clone()).unwrap_or_default();
                let mut target = accounts.target.clone();
                combo("account-target", current, width).show_ui(ui, |ui| {
                    for (id, label) in &logins {
                        ui.selectable_value(&mut target, id.clone(), label);
                    }
                });
                if target != accounts.target {
                    accounts.target = target;
                    accounts.profile = PRIMARY_ACCOUNT.into();
                    accounts.adding = false;
                    accounts.load(page);
                }
                let choices = page.m.library.login_choices(&m);
                if !choices.is_empty() {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        field_label(ui, page.tr("Login profile"));
                        let label = |id: &str, title: &str| if id == PRIMARY_ACCOUNT { page.tr(title) } else { title.to_string() };
                        let current = choices.iter().find(|(id, _)| *id == accounts.profile).map(|(id, t)| label(id, t)).unwrap_or_default();
                        let mut profile = accounts.profile.clone();
                        ui.add_enabled_ui(!busy, |ui| {
                            combo("account-profile", current, width).show_ui(ui, |ui| {
                                for (id, title) in &choices {
                                    ui.selectable_value(&mut profile, id.clone(), label(id, title));
                                }
                            });
                        });
                        if profile != accounts.profile {
                            accounts.profile = profile;
                            accounts.adding = false;
                            accounts.load(page);
                        }
                    });
                }
                let entry = m.login_accounts.iter().find(|e| e.id == accounts.profile).cloned();
                if accounts.adding || entry.is_some() {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        field_label(ui, page.tr("Profile name"));
                        ui.add(egui::TextEdit::singleline(&mut accounts.alias).char_limit(40).desired_width(f32::INFINITY));
                    });
                }
                field_label(ui, page.tr("Login ID / email"));
                ui.add_enabled(!busy, egui::TextEdit::singleline(&mut accounts.account).desired_width(f32::INFINITY));
                field_label(ui, page.tr("Password"));
                let password = ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut accounts.password)
                        .password(true)
                        .hint_text(page.tr("Leave blank to keep saved password"))
                        .desired_width(f32::INFINITY),
                );
                if password.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    save = true;
                }
                if entry.is_some() && !accounts.adding && ui.add_enabled(!busy, egui::Button::new(page.tr("Remove profile"))).clicked() {
                    if !accounts.confirm_remove {
                        accounts.confirm_remove = true;
                        self.say("Select Remove profile again to confirm.", false);
                    } else {
                        match page.m.library.remove_extra_account(&CredentialStore, &m.id, &accounts.profile) {
                            Ok(()) => {
                                accounts.profile = PRIMARY_ACCOUNT.into();
                                accounts.load(page);
                                self.say("Login profile removed.", false);
                            }
                            Err(error) => self.say(error.to_string(), true),
                        }
                    }
                }
            });
        });
        let target = page.m.library.get(&accounts.target).cloned();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let enabled = target.is_some() && !busy;
            if accounts.adding {
                if ui.button(page.tr("Cancel")).clicked() {
                    accounts.adding = false;
                    accounts.load(page);
                }
            } else {
                let can_add = target
                    .as_ref()
                    .is_some_and(|m| page.m.library.primary_registered(m) && m.login_accounts.len() < MAX_EXTRA_ACCOUNTS);
                if ui.add_enabled(enabled && can_add, egui::Button::new(page.tr("Add profile"))).clicked() {
                    accounts.adding = true;
                    accounts.load(page);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(enabled, egui::Button::new(page.tr("Save credentials")).with_class(PRIMARY)).clicked() {
                    save = true;
                }
            });
        });
        if save && !busy && let Some(m) = target {
            let account = accounts.account.trim().to_string();
            let result = if accounts.adding || accounts.profile != PRIMARY_ACCOUNT {
                let id = if accounts.adding { String::new() } else { accounts.profile.clone() };
                page.m
                    .library
                    .save_extra_account(&CredentialStore, &m.id, &id, accounts.alias.trim(), &account, &accounts.password)
                    .map(Some)
            } else {
                page.m.library.save_login_credentials(&CredentialStore, &m.id, &account, &accounts.password).map(|_| None)
            };
            match result {
                Ok(identity) => {
                    if let Some(identity) = identity {
                        accounts.profile = identity;
                    }
                    accounts.adding = false;
                    accounts.load(page);
                    self.say("Login credentials saved.", false);
                    page.cmd(crate::controller::Command::LibraryChanged);
                }
                Err(error) => self.say(error.to_string(), true),
            }
        }
        if keep {
            self.accounts = Some(accounts);
        } else if let Some(id) = self.draft.take().map(|d| d.m.id) {
            // The editor below still holds the macro from before: saving it would undo the
            // accounts just changed, so open it again from the library.
            if let Some(m) = page.m.library.get(&id).cloned() {
                self.open(page, Some(m), "");
                if let Some(draft) = &mut self.draft {
                    draft.show_credentials();
                }
            }
        }
    }
}
