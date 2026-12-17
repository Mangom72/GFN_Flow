//! Settings → Cloud save: Google sign-in, sync status and the optional sync passphrase.

use eframe::egui::{self, RichText};
use serde_json::json;

use super::{DANGER, MUTED, Page, TEXT, field_label, help, local_time, muted, primary, switch};
use crate::controller::{Command, Hidden};

const GUIDE_KO: &str = "https://github.com/Mangom72/GFN_Flow/blob/main/docs/CLOUD.md";
const GUIDE_EN: &str = "https://github.com/Mangom72/GFN_Flow/blob/main/docs/CLOUD.en.md";

pub const INFO: [(&str, &str); 3] = [
    (
        "Cloud save",
        "Macros, visual workflows, settings and game passwords are saved in a hidden folder of your Google Drive that only GFN Flow can open. Sign in on another PC with the same account to use them there.",
    ),
    (
        "Save game passwords too",
        "Game accounts and passwords used by login macros are saved with the rest. Without a sync passphrase they are protected by your Google account, so turn on 2-Step Verification for it.",
    ),
    (
        "Lock with a sync passphrase",
        "Everything is locked with a passphrase that only you know before it leaves this PC. Not even Google can read it. Enter the same passphrase on each PC. If you forget it, the cloud copy cannot be recovered.",
    ),
];

fn info(title: &str) -> &'static str {
    INFO.iter().find(|(k, _)| *k == title).map(|(_, v)| *v).unwrap_or("")
}

#[derive(Default)]
pub struct Panel {
    client_id: Option<String>,
    client_secret: String,
    editing_client: bool,
    passphrase: String,
    changing_passphrase: bool,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let cloud = &page.m.cloud;
        let (email, signing_in, has_client) = (cloud.email.clone(), cloud.signing_in, cloud.has_client);
        if !cloud.error.is_empty() {
            ui.label(RichText::new(page.tr(&cloud.error)).color(DANGER).size(11.0));
        }
        if email.is_empty() {
            muted(ui, page.tr("Sign in with Google to keep your macros and passwords in your Google Drive and use them on other PCs."));
            if !has_client || self.editing_client {
                self.client(ui, page, has_client);
            } else if signing_in {
                muted(ui, page.tr("Choose your Google account in the browser that opened."));
                if ui.button(page.tr("Cancel")).clicked() {
                    page.cmd(Command::CloudCancelSignIn);
                }
            } else {
                ui.horizontal(|ui| {
                    if ui.add(primary(page.tr("Sign in with Google"))).clicked() {
                        page.cmd(Command::CloudSignIn);
                    }
                    if ui.button(page.tr("Change the Google app")).clicked() {
                        self.editing_client = true;
                    }
                });
            }
            return;
        }
        self.account(ui, page, &email);
    }

    fn account(&mut self, ui: &mut egui::Ui, page: &mut Page, email: &str) {
        let cloud = &page.m.cloud;
        let (syncing, conflict, locked, synced_at, has_passphrase) =
            (cloud.syncing, cloud.conflict, cloud.locked, cloud.synced_at, cloud.has_passphrase);
        ui.horizontal(|ui| {
            ui.label(RichText::new(page.tr("Google account")).size(13.0).color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(email).size(12.0).color(MUTED)).truncate());
            });
        });
        let status = if syncing {
            page.tr("Syncing…")
        } else if let Some(at) = synced_at {
            gfn_core::i18n::format(&page.tr("Last synced {time}"), &[("time", &local_time(at))])
        } else {
            page.tr("Waiting for the first sync.")
        };
        muted(ui, status);
        if conflict {
            ui.label(RichText::new(page.tr("This PC and the cloud copy both changed.")).color(DANGER).size(12.0));
            muted(ui, page.tr("Choose the copy to keep. The other copy is kept in the backup folder on this PC."));
            ui.horizontal(|ui| {
                if ui.button(page.tr("Use the cloud copy")).clicked() {
                    page.cmd(Command::CloudChoose(true));
                }
                if ui.button(page.tr("Keep this PC's copy")).clicked() {
                    page.cmd(Command::CloudChoose(false));
                }
            });
        }
        if let Some(wrong) = locked {
            let text = if wrong {
                "This passphrase does not open the cloud copy. Enter the passphrase used on the other PC."
            } else {
                "The cloud copy is locked with a sync passphrase. Enter it to continue."
            };
            ui.label(RichText::new(page.tr(text)).color(DANGER).size(12.0));
            self.passphrase(ui, page);
        }
        self.toggle(ui, page, "Save game passwords too", "cloud_secrets");
        self.toggle(ui, page, "Lock with a sync passphrase", "cloud_encrypt");
        if page.m.settings.bool("cloud_encrypt") && locked.is_none() {
            if !has_passphrase || self.changing_passphrase {
                self.passphrase(ui, page);
            } else {
                ui.horizontal(|ui| {
                    muted(ui, page.tr("The sync passphrase is saved on this PC."));
                    if ui.button(page.tr("Change")).clicked() {
                        self.changing_passphrase = true;
                    }
                });
            }
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!syncing, egui::Button::new(page.tr("Sync now"))).clicked() {
                page.cmd(Command::CloudSync);
            }
            if ui.button(page.tr("Sign out")).clicked() {
                page.cmd(Command::CloudSignOut);
            }
        });
    }

    fn toggle(&mut self, ui: &mut egui::Ui, page: &mut Page, title: &str, key: &str) {
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.label(RichText::new(page.tr(title)).size(13.0).color(TEXT));
            help(ui, &page.tr(info(title)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut on = page.m.settings.bool(key);
                if switch(ui, &mut on).changed() && page.m.settings.set(key, json!(on)).is_ok() {
                    page.cmd(Command::SettingsChanged);
                }
            });
        });
    }

    fn passphrase(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            field_label(ui, page.tr("Sync passphrase"));
            let entry = egui::TextEdit::singleline(&mut self.passphrase)
                .password(true)
                .hint_text(page.tr("At least 8 characters"))
                .desired_width(f32::INFINITY);
            ui.add(entry);
            muted(ui, page.tr("Use the same passphrase on every PC. If you forget it, the cloud copy cannot be recovered."));
            let long_enough = self.passphrase.chars().count() >= gfn_core::cloud::PASSPHRASE_MIN;
            if ui.add_enabled(long_enough, egui::Button::new(page.tr("Save passphrase"))).clicked() {
                page.cmd(Command::CloudPassphrase(Hidden(std::mem::take(&mut self.passphrase))));
                self.changing_passphrase = false;
            }
        });
    }

    fn client(&mut self, ui: &mut egui::Ui, page: &mut Page, has_client: bool) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            muted(ui, page.tr("First make a Google app for GFN Flow in Google Cloud. It is free and done once; the guide shows each step."));
            field_label(ui, page.tr("Client ID"));
            let saved = page.m.settings.str("cloud_client_id").to_string();
            let id = self.client_id.get_or_insert(saved);
            ui.add(egui::TextEdit::singleline(id).hint_text("….apps.googleusercontent.com").desired_width(f32::INFINITY));
            field_label(ui, page.tr("Client secret"));
            ui.add(egui::TextEdit::singleline(&mut self.client_secret).password(true).desired_width(f32::INFINITY));
            let id = id.trim().to_string();
            let valid = !id.is_empty() && gfn_core::settings::valid_client_id(&id);
            if !id.is_empty() && !valid {
                ui.label(RichText::new(page.tr("A client ID ends with .apps.googleusercontent.com.")).color(DANGER).size(11.0));
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(valid, primary(page.tr("Save"))).clicked() {
                    page.cmd(Command::CloudClient(id.clone(), Hidden(std::mem::take(&mut self.client_secret))));
                    self.editing_client = false;
                    self.client_id = None;
                }
                let guide = if page.m.settings.language() == "ko" { GUIDE_KO } else { GUIDE_EN };
                if ui.button(page.tr("Open the guide")).on_hover_text(guide).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(guide));
                }
                if has_client && ui.button(page.tr("Cancel")).clicked() {
                    self.editing_client = false;
                    self.client_id = None;
                    self.client_secret.clear();
                }
            });
        });
    }
}
