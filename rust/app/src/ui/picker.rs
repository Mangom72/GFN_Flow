//! The F9 picker: the detected game's macros, Run, and the VPN / anti-AFK tools.

use eframe::egui::{self, RichText};

use super::{ACCENT, DANGER, MUTED, Page, danger, heading, help, muted, primary, status};
use crate::controller::Command;
use crate::model::View;

#[derive(Default)]
pub struct State {
    selected: Option<String>,
    confirm_restart: bool,
    /// The pointer is over the VPN button: one latency check per hover.
    latency_hover: bool,
}

struct Row {
    id: String,
    name: String,
    detail: String,
    login: bool,
    full_login: bool,
}

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        if page.m.login_choice.is_some() {
            self.login_choice(ui, page);
            return;
        }
        if self.confirm_restart {
            self.restart_confirmation(ui, page);
            return;
        }
        let game = page.m.game.clone();
        let rows = self.rows(page);
        // Header.
        ui.horizontal(|ui| {
            let title = match page.m.game_title() {
                Some(name) => gfn_core::i18n::format(&page.tr("{game} macros"), &[("game", &name)]),
                None => page.tr("GFN macros"),
            };
            ui.add(egui::Label::new(RichText::new(title).size(16.0).strong()).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("×").on_hover_text(page.tr("Close")).clicked() {
                    page.cmd(Command::Close);
                }
                if ui.button(page.tr("Settings")).clicked() {
                    page.cmd(Command::Show(View::Settings));
                }
                if ui.add_enabled(!page.m.busy, egui::Button::new(page.tr("Macro Studio"))).on_hover_text(page.tr("Manage macros")).clicked() {
                    page.cmd(Command::Show(View::Studio));
                }
                if page.m.pending.is_some() && ui.button(page.tr("Stop")).clicked() {
                    page.cmd(Command::CancelPending);
                }
            });
        });
        if game.is_none() {
            ui.label(RichText::new(page.tr("No active game")).color(MUTED));
        }
        status(ui, page);
        // Keyboard: arrows select, Enter runs, Esc closes.
        let (up, down, enter, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if escape {
            page.cmd(Command::Close);
        }
        if up || down {
            let index = self.selected.as_ref().and_then(|id| rows.iter().position(|r| &r.id == id));
            let next = match (index, down) {
                (None, _) => 0,
                (Some(i), true) => (i + 1).min(rows.len().saturating_sub(1)),
                (Some(i), false) => i.saturating_sub(1),
            };
            self.selected = rows.get(next).map(|r| r.id.clone());
        }
        if enter && game.is_some() && !page.m.busy
            && let Some(id) = &self.selected {
                page.cmd(Command::Run { id: id.clone(), full: false, account: None });
            }
        let footer_height = if self.selected.is_some() { 84.0 } else { 44.0 };
        let list_height = (ui.available_height() - footer_height).max(60.0);
        egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, false]).show(ui, |ui| {
            for (kind, title) in gfn_core::library::TYPES {
                let members: Vec<&Row> = rows.iter().filter(|r| r.login == (kind == "login")).collect();
                let header = format!("{}  {}", page.tr(title), members.len());
                egui::CollapsingHeader::new(RichText::new(header).color(MUTED).size(12.0).strong())
                    .id_salt(kind)
                    .default_open(true)
                    .show(ui, |ui| {
                        if members.is_empty() {
                            muted(ui, page.tr("No macros to show."));
                        }
                        for row in members {
                            let selected = self.selected.as_ref() == Some(&row.id);
                            let response = super::row(ui, selected, &row.name, &row.detail, super::TEXT).on_hover_text(&row.name);
                            if response.clicked() {
                                self.selected = Some(row.id.clone());
                            }
                            if response.double_clicked() && game.is_some() && !page.m.busy {
                                page.cmd(Command::Run { id: row.id.clone(), full: false, account: None });
                            }
                        }
                    });
            }
        });
        // Footer: the selection's actions, then the tools.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            self.tools(ui, page);
            if let Some(row) = self.selected.as_ref().and_then(|id| rows.iter().find(|r| &r.id == id)) {
                ui.horizontal(|ui| {
                    let enabled = game.is_some() && !page.m.busy;
                    if ui.add_enabled(enabled, primary(page.tr("Run"))).clicked() {
                        page.cmd(Command::Run { id: row.id.clone(), full: false, account: None });
                    }
                    if row.full_login && ui.add_enabled(enabled, egui::Button::new(page.tr("Full login"))).clicked() {
                        page.cmd(Command::Run { id: row.id.clone(), full: true, account: None });
                    }
                    if game.is_none() && ui.add_enabled(!page.m.busy, egui::Button::new(page.tr("Run on next F9"))).clicked() {
                        page.cmd(Command::Queue(row.id.clone()));
                    }
                });
            }
        });
    }

    fn rows(&mut self, page: &Page) -> Vec<Row> {
        let library = &page.m.library;
        let macros: Vec<&gfn_core::library::Macro> = match &page.m.game {
            Some((window, _)) => library.matching(&window.title, false),
            None => library.macros().iter().filter(|m| !m.hidden && m.enabled).collect(),
        };
        let rows: Vec<Row> = macros
            .into_iter()
            .map(|m| {
                let steps = gfn_core::i18n::format(&page.tr("{count} actions"), &[("count", &m.steps.len().to_string())]);
                let mut detail = steps;
                if page.m.game.is_none() && !m.game.is_empty() {
                    detail = format!("{} · {detail}", m.game);
                }
                if !m.shortcut.is_empty() {
                    detail = format!("{detail} · {}", m.shortcut);
                }
                Row {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    detail,
                    login: m.is_login(),
                    full_login: m.is_login() && (!m.source_profile.is_empty() || m.login_limit > 0),
                }
            })
            .collect();
        // Login rows first, in the order the sections show them.
        let mut ordered: Vec<Row> = Vec::with_capacity(rows.len());
        let (login, normal): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|r| r.login);
        ordered.extend(login);
        ordered.extend(normal);
        if self.selected.as_ref().is_some_and(|id| !ordered.iter().any(|r| &r.id == id)) {
            self.selected = None;
        }
        ordered
    }

    fn tools(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.horizontal(|ui| {
            let busy = page.m.busy;
            let vpn = page.m.vpn;
            let vpn_title = match vpn {
                Some(true) => "Disconnect VPN",
                Some(false) => "Connect VPN",
                None => "VPN status unavailable. Waiting for a fresh status check.",
            };
            let key = page.m.shortcut_name("vpn");
            let tip = if key.is_empty() || vpn.is_none() { page.tr(vpn_title) } else { format!("{} · {key}", page.tr(vpn_title)) };
            let text = RichText::new("VPN").color(if vpn == Some(true) { ACCENT } else { super::TEXT });
            let latency = match page.m.vpn_panel.latency {
                None => page.tr("Checking GFN latency…"),
                Some(Some(ms)) => gfn_core::i18n::format(&page.tr("GFN latency: {latency} ms"), &[("latency", &format!("{ms}"))]),
                Some(None) => page.tr("GFN latency unavailable"),
            };
            let tip = format!("{tip}
{latency}");
            let response = ui.add_enabled(vpn.is_some() && !busy, egui::Button::new(text));
            let hovered = response.contains_pointer();
            if hovered && !self.latency_hover {
                page.cmd(Command::VpnLatency);
            }
            self.latency_hover = hovered;
            let response = response.on_hover_text(&tip).on_disabled_hover_text(&tip);
            if response.clicked() {
                page.cmd(Command::Vpn);
            }
            let afk = page.m.afk == Some(true);
            let afk_title = if afk { "Disable anti-AFK" } else { "Enable anti-AFK" };
            let text = RichText::new(page.tr("Anti-AFK")).color(if afk { ACCENT } else { super::TEXT });
            let can = !busy && (page.m.game.is_some() || afk);
            if ui.add_enabled(can, egui::Button::new(text)).on_hover_text(page.tr(afk_title)).clicked() {
                page.cmd(Command::Afk);
            }
            let calibratable = page.m.game.as_ref().is_some_and(|g| gfn_core::profiles::detect_profile(&page.m.legacy.profiles, &g.0.title).is_some());
            ui.menu_button("⋯", |ui| {
                if ui
                    .add_enabled(calibratable && !busy, egui::Button::new(page.tr("Calibrate login")))
                    .on_hover_text(page.tr("Re-record the click positions of this game's login. Needs the game open."))
                    .clicked()
                {
                    page.cmd(Command::Calibrate);
                    ui.close();
                }
                if ui.add_enabled(!busy, egui::Button::new(page.tr("Force restart GeForce NOW…"))).clicked() {
                    self.confirm_restart = true;
                    ui.close();
                }
            })
            .response
            .on_hover_text(page.tr("More tools"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut detail = page.tr(&page.m.message);
                detail.push_str("\n\n");
                detail.push_str(&page.tr(
                    "F9 · open / stop\nF10 · VPN on / off\n↑ ↓ · select   Enter · run   Esc · back\nF9 behavior can be changed in Settings.",
                ));
                let mark = RichText::new(if page.m.warning() { "(!)" } else { "(?)" }).color(if page.m.warning() { DANGER } else { MUTED });
                ui.add(egui::Label::new(mark).sense(egui::Sense::hover())).on_hover_text(detail);
            });
        });
    }

    fn login_choice(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let Some(choice) = page.m.login_choice.clone() else { return };
        heading(ui, page.tr("Choose an account"));
        let name = page.m.library.get(&choice.macro_id).map(|m| m.name.clone()).unwrap_or_default();
        muted(ui, name);
        ui.add_space(6.0);
        for (id, label) in &choice.choices {
            let text = if id == gfn_core::library::PRIMARY_ACCOUNT { page.tr(label) } else { label.clone() };
            if ui.add_sized([ui.available_width(), 34.0], egui::Button::new(text)).clicked() {
                page.cmd(Command::Run { id: choice.macro_id.clone(), full: choice.full, account: Some(id.clone()) });
            }
        }
        ui.add_space(6.0);
        if ui.button(page.tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            page.cmd(Command::DismissLoginChoice);
        }
    }

    fn restart_confirmation(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        heading(ui, page.tr("Force restart GeForce NOW?"));
        ui.add(
            egui::Label::new(page.tr(
                "This connects the selected VPN, closes your GFN session and relaunches the app. Unsaved game progress may be lost.",
            ))
            .wrap(),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(page.tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.confirm_restart = false;
            }
            if ui.add(danger(page.tr("Force restart"))).clicked() {
                self.confirm_restart = false;
                page.cmd(Command::RestartGfn);
            }
        });
        let _ = help;
    }
}
