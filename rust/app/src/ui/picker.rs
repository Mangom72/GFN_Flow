//! The F9 picker: the detected game's macros, Run, and the VPN / anti-AFK tools.

use eframe::egui::{self, RichText};
use egui::class::HasClasses as _;

use super::{
    DANGER_CLASS, INFO, LINE, PRIMARY, Page, SURFACE, TEXT, TOOL_ACTIVE, font, group_empty, group_header, heading, icon,
    icon_button, icon_button_class, labeled, muted, rule,
};
use crate::controller::Command;
use crate::model::{CHOOSE_MESSAGE, DEFAULT_MESSAGE, View};

#[derive(Default)]
pub struct State {
    selected: Option<String>,
    confirm_restart: bool,
    /// The pointer is over the VPN button: one latency check per hover.
    latency_hover: bool,
    /// The status popover pinned by clicking the (i) button.
    status_pinned: bool,
    discord: super::discord::Chooser,
}

struct Row {
    id: String,
    name: String,
    detail: String,
    login: bool,
    full_login: bool,
}

const SHORTCUTS: &str = "F9 · open / stop\nF10 · VPN on / off\n↑ ↓ · select   Enter · run   Esc · back\nTab · next control   Ctrl+L · Library\nGuide · open   D-pad · navigate   A · select   B · back\nLB / RB · previous / next control\nF9 behavior can be changed in Settings.";

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        if page.m.login_choice.is_some() {
            self.login_choice(ui, page);
            return;
        }
        let game = page.m.game.clone();
        let rows = self.rows(page);
        self.header(ui, page);
        if game.is_none() {
            ui.label(RichText::new(page.tr("No active game")).font(font(14.0, 600)).color(TEXT));
        }
        // Nothing to run yet: say how to make the first macro instead of asking to choose one.
        if rows.is_empty() && [CHOOSE_MESSAGE, DEFAULT_MESSAGE].contains(&page.m.message.as_str()) {
            let guide = if game.is_some() {
                "No macros for this game yet. Select \"Record a macro for this game\" below to make one."
            } else {
                "Start a game in GeForce NOW, then press F9 to record your first macro."
            };
            muted(ui, page.tr(guide));
        } else {
            super::status(ui, page);
        }
        // Keyboard: arrows select, Enter runs, Esc closes; the restart card takes them while open.
        if !self.confirm_restart && !self.discord.is_open() {
            self.keyboard(ui, page, &rows);
        }
        let selected = self.selected.as_ref().and_then(|id| rows.iter().find(|r| &r.id == id));
        // Footer heights: each bar is a 1 px rule, 8 px padding and a 28 px row, 8 px apart.
        let bar = 1.0 + 8.0 + 28.0;
        let footer = bar + if selected.is_some() { bar + 8.0 } else { 0.0 };
        let list_height = (ui.available_height() - footer - 8.0).max(60.0);
        super::scroll(ui, egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, false]), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, (kind, title)) in gfn_core::library::TYPES.into_iter().enumerate() {
                if index > 0 {
                    ui.add_space(10.0);
                }
                let members: Vec<&Row> = rows.iter().filter(|r| r.login == (kind == "login")).collect();
                let id = egui::Id::NULL.with(("picker-group", kind));
                let tip = page.tr(&format!("Collapse or expand {}", title.to_lowercase()));
                let open = group_header(ui, id, &page.tr(title), members.len(), &tip);
                if !open {
                    if members.iter().any(|r| self.selected.as_ref() == Some(&r.id)) {
                        self.selected = None;
                    }
                    continue;
                }
                ui.add_space(2.0);
                if members.is_empty() {
                    group_empty(ui, &page.tr(super::empty_group(kind)));
                }
                for row in members {
                    let is_selected = self.selected.as_ref() == Some(&row.id);
                    let response = super::row(ui, is_selected, &row.name, &row.detail, TEXT);
                    if response.clicked() {
                        self.selected = Some(row.id.clone());
                    }
                    if response.double_clicked() && game.is_some() && !page.m.busy {
                        page.cmd(Command::Run { id: row.id.clone(), full: false, account: None });
                    }
                }
            }
            if game.is_some() {
                // Shortest path to a new macro: a draft for this game, recording armed.
                ui.add_space(8.0);
                let button = labeled(ui.ctx(), "media-record", page.tr("Record a macro for this game"));
                if ui.add_enabled(!page.m.busy, button).clicked() {
                    page.m.record_new = true;
                    page.cmd(Command::Show(View::Studio));
                }
            }
        });
        // Footer: the selection's actions, then the tools.
        let selected = self.selected.as_ref().and_then(|id| rows.iter().find(|r| &r.id == id));
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.tools(ui, page);
            ui.add_space(8.0);
            rule(ui);
            if let Some(row) = selected {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let enabled = game.is_some() && !page.m.busy;
                    if ui.add_enabled(enabled, primary_icon(ui.ctx(), "media-playback-start", page.tr("Run"))).clicked() {
                        page.cmd(Command::Run { id: row.id.clone(), full: false, account: None });
                    }
                    if row.full_login && ui.add_enabled(enabled, labeled(ui.ctx(), "media-skip-forward", page.tr("Full login"))).on_hover_text(page.tr("Runs every action, past the login action limit.")).clicked() {
                        page.cmd(Command::Run { id: row.id.clone(), full: true, account: None });
                    }
                });
                ui.add_space(8.0);
                rule(ui);
            }
        });
        if self.confirm_restart {
            self.restart_confirmation(ui, page);
        }
        self.discord.ui(ui, page);
    }

    fn header(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let title = match page.m.shown_game_title() {
                Some(name) => gfn_core::i18n::format(&page.tr("{game} macros"), &[("game", &name)]),
                None => page.tr("GFN macros"),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, "window-close", &page.tr("Close"), true).clicked() {
                    page.cmd(Command::Close);
                }
                if icon_button(ui, "emblem-system", &page.tr("Settings"), true).clicked() {
                    page.cmd(Command::Show(View::Settings));
                }
                if icon_button(ui, "view-grid", &page.tr("Manage macros"), !page.m.busy).clicked() {
                    page.cmd(Command::Show(View::Studio));
                }
                if (page.m.pending.is_some() || page.m.point_capture.is_some() || page.m.armed()) && icon_button(ui, "media-playback-stop", &page.tr("Stop"), true).clicked() {
                    page.cmd(Command::CancelPending);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    heading(ui, title.clone()).on_hover_text(&title);
                });
            });
        });
    }

    fn keyboard(&mut self, ui: &mut egui::Ui, page: &mut Page, rows: &[Row]) {
        let (up, down, enter, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::L)) && !page.m.busy {
            page.cmd(Command::Show(View::Studio));
        }
        // A focused control (Tab / controller) takes Enter and the arrows itself.
        let focused = ui.memory(|m| m.focused().is_some());
        if escape {
            page.cmd(Command::Close);
        }
        if (up || down) && !focused {
            let index = self.selected.as_ref().and_then(|id| rows.iter().position(|r| &r.id == id));
            let next = match (index, down) {
                (None, _) => 0,
                (Some(i), true) => (i + 1).min(rows.len().saturating_sub(1)),
                (Some(i), false) => i.saturating_sub(1),
            };
            self.selected = rows.get(next).map(|r| r.id.clone());
        }
        if enter && !focused && page.m.game.is_some() && !page.m.busy
            && let Some(id) = &self.selected
        {
            page.cmd(Command::Run { id: id.clone(), full: false, account: None });
        }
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
                // The header already names the detected game; without one, rows add their game.
                let count = m.steps.len();
                let template = if count == 1 { "{count} action" } else { "{count} actions" };
                let mut detail = gfn_core::i18n::format(&page.tr(template), &[("count", &count.to_string())]);
                if page.m.game.is_none() && !m.game.is_empty() {
                    detail = format!("{} · {detail}", m.game);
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
        let (login, normal): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|r| r.login);
        let mut ordered = login;
        ordered.extend(normal);
        if self.selected.as_ref().is_some_and(|id| !ordered.iter().any(|r| &r.id == id)) {
            self.selected = None;
        }
        ordered
    }

    fn tools(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let busy = page.m.busy;
            let vpn = page.m.vpn;
            let vpn_title = match vpn {
                Some(true) => "Disconnect VPN",
                Some(false) => "Connect VPN",
                None => "Checking VPN status…",
            };
            let key = page.m.shortcut_name("vpn");
            let tip = match vpn {
                None if page.m.vpn_panel.missing => page.tr("VPN is not set up. It is optional; see Settings → VPN."),
                None => page.tr("VPN status unavailable. Waiting for a fresh status check."),
                Some(_) if key.is_empty() => page.tr(vpn_title),
                Some(_) => format!("{} · {key}", page.tr(vpn_title)),
            };
            let latency = match page.m.vpn_panel.latency {
                None => page.tr("Checking GFN latency…"),
                Some(Some(ms)) => gfn_core::i18n::format(&page.tr("GFN latency: {latency} ms"), &[("latency", &format!("{ms}"))]),
                Some(None) => page.tr("GFN latency unavailable"),
            };
            let tip = if page.m.vpn_panel.missing { tip } else { format!("{tip}\n{latency}") };
            let class = (vpn == Some(true)).then_some(TOOL_ACTIVE);
            let response = icon_button_class(ui, "network-vpn", "", vpn.is_some() && !busy, class);
            let hovered = response.contains_pointer();
            if hovered && !self.latency_hover {
                page.cmd(Command::VpnLatency);
            }
            self.latency_hover = hovered;
            if response.on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
                page.cmd(Command::Vpn);
            }
            let afk = page.m.afk;
            let afk_title = match afk {
                Some(true) => "Disable anti-AFK",
                Some(false) => "Enable anti-AFK",
                None => "Anti-AFK status unavailable",
            };
            let mut tip = format!("{}\n{}", page.tr(afk_title), page.tr("Moves the mouse slightly every 5 minutes, so GFN does not disconnect you for being idle."));
            if page.m.game.is_none() && afk == Some(false) {
                tip = format!("{tip}\n{}", page.tr("Open a GFN game first."));
            }
            let can = afk.is_some() && !busy && (page.m.game.is_some() || afk == Some(true));
            let class = (afk == Some(true)).then_some(TOOL_ACTIVE);
            if icon_button_class(ui, "input-mouse", &tip, can, class).clicked() {
                page.cmd(Command::Afk);
            }
            if page.m.settings.bool("discord") {
                let title = page.m.discord.title.clone();
                let tip = format!("{}\n{}", page.tr("Game to show on Discord"), super::discord::status_text(page));
                let class = (!page.m.discord.shown.is_empty()).then_some(TOOL_ACTIVE);
                let response = icon_button_class(ui, "input-gaming", "", !title.is_empty(), class);
                if response.on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
                    self.discord.open(title);
                }
            }
            let calibratable = page.m.game.as_ref().is_some_and(|g| gfn_core::profiles::detect_profile(&page.m.legacy.profiles, &g.0.title).is_some());
            let more = egui::Button::image(icon(ui.ctx(), "view-more"));
            let (response, _) = egui::containers::menu::MenuButton::from_button(more).ui(ui, |ui| {
                ui.set_min_width(180.0);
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
            });
            response.on_hover_text(page.tr("More tools"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let warning = page.m.warning();
                let detail = format!("{}\n\n{}", page.tr(&page.m.message), page.tr(SHORTCUTS));
                let name = if warning { "dialog-warning" } else { "dialog-information" };
                let class = if warning { DANGER_CLASS } else { INFO };
                let tip = format!("{}\n{}", page.tr(&page.m.message), page.tr("Status and shortcuts"));
                let response = icon_button_class(ui, name, tip.trim(), true, Some(class));
                if response.clicked() {
                    self.status_pinned = !self.status_pinned;
                }
                if self.status_pinned {
                    let popup = egui::Popup::from_response(&response).open(true).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                    let shown = popup.show(|ui| {
                        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.set_max_width(320.0);
                            muted(ui, detail.trim());
                        });
                    });
                    if shown.is_none() || ui.input(|i| i.pointer.any_click()) && !response.clicked() && !response.contains_pointer() {
                        self.status_pinned = false;
                    }
                }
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

    /// The confirmation card over a dark shade (.confirmation-shade / .confirmation-card).
    fn restart_confirmation(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let width = (ui.ctx().content_rect().width() - 64.0).min(320.0);
        let frame = egui::Frame::new()
            .fill(SURFACE)
            .stroke(egui::Stroke::new(1.0, LINE))
            .corner_radius(8)
            .inner_margin(egui::Margin::same(14));
        let modal = egui::Modal::new(egui::Id::NULL.with("restart-confirmation"))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(178))
            .show(ui.ctx(), |ui| {
                ui.set_width(width - 30.0);
                ui.spacing_mut().item_spacing.y = 12.0;
                super::section(ui, page.tr("Force restart GeForce NOW?"));
                muted(
                    ui,
                    page.tr("This connects the selected VPN, closes your GFN session and relaunches the app. Unsaved game progress may be lost."),
                );
                let mut confirmed = false;
                let mut cancelled = false;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui.add(egui::Button::new(page.tr("Force restart")).with_class(DANGER_CLASS)).clicked() {
                        confirmed = true;
                    }
                    if ui.button(page.tr("Cancel")).clicked() {
                        cancelled = true;
                    }
                });
                (confirmed, cancelled)
            });
        let (confirmed, cancelled) = modal.inner;
        if confirmed {
            self.confirm_restart = false;
            page.cmd(Command::RestartGfn);
        } else if cancelled || modal.should_close() {
            self.confirm_restart = false;
        }
    }
}

/// The primary button with its icon (Run).
fn primary_icon(ctx: &egui::Context, name: &str, text: String) -> egui::Button<'static> {
    egui::Button::image_and_text(icon(ctx, name), text).with_class(PRIMARY)
}
