//! The VPN part of Settings: WireGuard profiles for each provider and country, connecting at
//! Windows startup, and the NordVPN Japan server test.

use eframe::egui::{self, RichText};
use serde_json::{Value, json};

use super::{DANGER, MUTED, Page, TEXT, bar_section, combo, font, help, icon, icon_button, muted, switch};
use crate::controller::Command;
use crate::tools::vpn::{COUNTRIES, LEGACY, PROVIDERS, country_name, provider};
use crate::tools::vpn_servers::{direct_connection_is_fastest, latest_profile_report};

const PROFILES_INFO: &str = "Pick a provider and country, then import its WireGuard .conf file (Get a WireGuard file shows where to download it). Use profile makes it the VPN that the VPN button and shortcut connect to.";
const BOOT_INFO: &str = "The VPN service connects with the selected profile when Windows starts, even if GFN Flow is closed.";
const COMPARE_INFO: &str = "At startup, tests the NordVPN Japan servers and connects to the fastest one. If testing fails, it keeps the current server.";
const TEST_INFO: &str = "Compares how quickly GFN answers through VPN servers in Tokyo and Osaka, and without the VPN. The fastest server is used from your next VPN connection. Run it before you play: it can slow down or interrupt a game, and a connected VPN turns off during the test and then reconnects. If no VPN is fastest, the VPN turns off 10 seconds after a game starts, for 24 hours on the same network. It does not measure picture quality or packet loss.";

const GUIDE_KO: &str = "https://github.com/Mangom72/GFN_Flow/blob/main/docs/INSTALL.md#vpn-선택-사항";
const GUIDE_EN: &str = "https://github.com/Mangom72/GFN_Flow/blob/main/docs/INSTALL.en.md#vpn-optional";

#[derive(Default)]
pub struct State {
    selection: Option<(String, String)>,
    search: String,
}

fn pair(value: &Value) -> Option<(String, String)> {
    Some((value[0].as_str()?.to_string(), value[1].as_str()?.to_string()))
}

/// Python's `f"{value:g}"` for the one-decimal values in reports.
fn short(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(String::from).unwrap_or(text)
}

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        ui.add_space(4.0);
        bar_section(ui, "VPN", None);
        if page.m.vpn_panel.missing {
            muted(ui, page.tr("Optional, and not set up on this PC. The guide shows how to install WireGuard and the GFN Flow VPN service."));
            let url = if page.m.settings.language() == "ko" { GUIDE_KO } else { GUIDE_EN };
            if ui.button(page.tr("Open the VPN setup guide")).on_hover_text(url).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            return;
        }
        let panel = &page.m.vpn_panel;
        let catalog = panel.catalog.clone();
        let (pending, testing) = (panel.pending, panel.testing);
        let active = catalog.as_ref().and_then(|c| pair(&c["active"]));
        let profiles: Vec<(String, String)> =
            catalog.as_ref().and_then(|c| c["profiles"].as_array().map(|p| p.iter().filter_map(pair).collect())).unwrap_or_default();
        if self.selection.is_none()
            && let Some(active) = &active {
                self.selection = Some(active.clone());
            }
        let selected = self.selection.clone().unwrap_or((LEGACY.0.into(), LEGACY.1.into()));
        let connected = page.m.vpn == Some(true);
        let available = catalog.is_some() && !pending && !testing;

        // Provider and country.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.label(RichText::new(page.tr("VPN provider")).size(13.0).color(TEXT));
            help(ui, &page.tr(PROFILES_INFO));
        });
        let mut choice = selected.clone();
        ui.add_enabled_ui(!pending, |ui| {
            combo("vpn-provider", provider(&choice.0).map(|p| p.0).unwrap_or(""), ui.available_width())
                .show_ui(ui, |ui| {
                    for (code, name, _) in PROVIDERS {
                        if ui.selectable_label(choice.0 == code, name).clicked() {
                            choice.0 = code.into();
                        }
                    }
                });
            ui.label(RichText::new(page.tr("VPN country")).size(13.0).color(TEXT));
            let saved: Vec<&str> = profiles.iter().filter(|(p, _)| *p == choice.0).map(|(_, c)| c.as_str()).collect();
            // CountryPicker: a flat MenuButton (caption, chevron) with a searchable popover.
            let caption = RichText::new(page.tr(country_name(&choice.1))).font(font(13.0, 600));
            let button = egui::Button::new((caption, egui::Atom::grow(), icon(ui.ctx(), "pan-down")))
                .min_size(egui::vec2(ui.available_width(), 32.0));
            let (response, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                ui.set_width(216.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(page.tr("Search countries"))
                        .prefix(icon(ui.ctx(), "system-search"))
                        .desired_width(f32::INFINITY),
                );
                let search = self.search.trim().to_lowercase();
                let mut matches: Vec<(&str, String)> = COUNTRIES
                    .iter()
                    .map(|(code, name)| (*code, page.tr(name)))
                    .filter(|(code, translated)| {
                        let english = country_name(code);
                        [code.to_lowercase(), english.to_lowercase(), translated.to_lowercase()].iter().any(|v| v.contains(&search))
                    })
                    .collect();
                matches.sort_by_key(|(code, name)| (code.to_lowercase() != search, !saved.contains(code), name.to_lowercase()));
                egui::ScrollArea::vertical().min_scrolled_height(156.0).max_height(220.0).show(ui, |ui| {
                    if matches.is_empty() {
                        muted(ui, page.tr("No countries match."));
                    }
                    for (code, name) in matches {
                        let mark = if saved.contains(&code) { " ✓" } else { "" };
                        let label = egui::Button::selectable(choice.1 == code, format!("{name} · {code}{mark}"))
                            .min_size(egui::vec2(ui.available_width(), 28.0));
                        if ui.add(label).clicked() {
                            choice.1 = code.into();
                            ui.close();
                        }
                    }
                });
            });
            if response.clicked() {
                self.search.clear();
            }
        });
        if choice != selected {
            self.selection = Some(choice.clone());
            page.m.vpn_panel.error.clear();
        }
        let selected = choice;
        let selection_json = json!({"provider": selected.0, "country": selected.1});
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if ui.add_enabled(available && !(connected && Some(&selected) == active.as_ref()), egui::Button::new(page.tr("Import .conf"))).clicked() {
                page.cmd(Command::VpnImport(selection_json.clone()));
            }
            let usable = available && !connected && profiles.contains(&selected) && Some(&selected) != active.as_ref();
            if ui.add_enabled(usable, egui::Button::new(page.tr("Use profile"))).clicked() {
                page.cmd(Command::VpnProfiles(b'u', Some(selection_json.clone())));
            }
        });
        // Profile status.
        let mut lines = Vec::new();
        if let Some(active) = active.as_ref().filter(|a| profiles.contains(a)) {
            lines.push(gfn_core::i18n::format(&page.tr("F10 profile: {provider} · {country}"), &[
                ("provider", &page.tr(provider(&active.0).map(|p| p.0).unwrap_or(""))),
                ("country", &page.tr(country_name(&active.1))),
            ]));
        }
        let error = page.m.vpn_panel.error.clone();
        if !error.is_empty() {
            lines.push(page.tr(&error));
        } else if pending || catalog.is_none() {
            lines.push(page.tr("Checking VPN profiles…"));
        } else if !profiles.contains(&selected) {
            lines.push(page.tr("Import the .conf for this country."));
        } else if Some(&selected) != active.as_ref() {
            lines.push(page.tr(if connected { "Disconnect with F10 to switch profiles." } else { "Profile saved. Select Use profile for F10." }));
        }
        if !lines.is_empty() {
            ui.add(egui::Label::new(RichText::new(lines.join("\n")).size(11.0).color(if error.is_empty() { MUTED } else { DANGER })).wrap());
        }
        // Startup connection.
        let supports_boot = catalog.as_ref().is_some_and(|c| c.get("boot_auto").is_some());
        let boot_enabled = supports_boot && catalog.as_ref().is_some_and(|c| c["boot_auto"] == true);
        let active_saved = active.as_ref().is_some_and(|a| profiles.contains(a));
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.label(RichText::new(page.tr("Connect VPN after restart")).size(13.0).color(TEXT));
            ui.add_space(10.0);
            help(ui, &page.tr(BOOT_INFO));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut on = boot_enabled;
                let enabled = available && supports_boot && (active_saved || boot_enabled);
                if ui.add_enabled_ui(enabled, |ui| switch(ui, &mut on)).inner.changed() {
                    page.cmd(Command::VpnProfiles(b'a', Some(json!({"enabled": on}))));
                }
            });
        });
        let hint = if catalog.is_some() && !supports_boot {
            "Update the VPN service to enable auto-connect."
        } else if catalog.is_some() && !active_saved {
            "Select a VPN profile first."
        } else {
            "Uses the selected profile when Windows starts, even if GFN Flow is closed."
        };
        ui.add(egui::Label::new(RichText::new(page.tr(hint)).size(11.0).color(MUTED)).wrap());
        if boot_enabled {
            let supports_compare = catalog.as_ref().is_some_and(|c| c.get("boot_compare").is_some());
            let compatible = active.as_ref().is_some_and(|a| (a.0.as_str(), a.1.as_str()) == LEGACY) && active_saved;
            ui.horizontal(|ui| {
              ui.add_space(16.0);
              ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.set_min_height(28.0);
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.label(RichText::new(page.tr("Compare VPN servers at startup")).size(13.0).color(TEXT));
                    ui.add_space(10.0);
                    help(ui, &page.tr(COMPARE_INFO));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut on = supports_compare && compatible && catalog.as_ref().is_some_and(|c| c["boot_compare"] == true);
                        let enabled = available && supports_compare && compatible;
                        if ui.add_enabled_ui(enabled, |ui| switch(ui, &mut on)).inner.changed() {
                            page.cmd(Command::VpnProfiles(b'a', Some(json!({"compare": on}))));
                        }
                    });
                });
                let hint = if !supports_compare {
                    "Update the VPN service to use startup comparison."
                } else if !compatible {
                    "Startup comparison is available for NordVPN Japan."
                } else {
                    "Connects to the best VPN server, or keeps the current server if testing fails."
                };
                ui.add(egui::Label::new(RichText::new(page.tr(hint)).size(11.0).color(MUTED)).wrap());
              });
            });
        }
        if let Some((_, url)) = provider(&selected.0).filter(|(_, url)| !url.is_empty())
            && ui.button(page.tr("Get a WireGuard file")).on_hover_text(url).clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        self.server_test(ui, page, catalog.as_ref(), &profiles, testing);
    }

    fn server_test(&mut self, ui: &mut egui::Ui, page: &mut Page, catalog: Option<&Value>, profiles: &[(String, String)], running: bool) {
        let legacy = (LEGACY.0.to_string(), LEGACY.1.to_string());
        let benchmark = catalog.is_some_and(|c| pair(&c["active"]).as_ref() == Some(&legacy) && profiles.contains(&legacy));
        if !(benchmark || running) {
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(page.tr("NordVPN Japan server test")).size(13.0).color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                help(ui, &page.tr(TEST_INFO));
                let title = if running { "Cancel server test" } else { "Find best JP server" };
                let name = if running { "media-playback-stop" } else { "system-search" };
                if icon_button(ui, name, &page.tr(title), running || !page.m.busy).clicked() {
                    page.cmd(if running { Command::VpnSearchCancel } else { Command::VpnSearch });
                }
            });
        });
        let in_game = page.m.game.is_some() || !page.m.sessions.games.is_empty();
        if running || (benchmark && in_game) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add(super::sized_icon(ui.ctx(), "dialog-warning", 16.0).tint(TEXT));
                muted(ui, page.tr("May interrupt gameplay"));
            })
            .response
            .on_hover_text(page.tr("Server testing may briefly increase latency or interrupt the game. If the VPN is on, it turns off during the test and then reconnects."));
        }
        let state = page.m.vpn_panel.test.clone();
        let report = if benchmark { latest_profile_report(catalog.unwrap_or(&Value::Null), &page.m.vpn_panel.report) } else { json!({}) };
        let error = state["error"].as_str().unwrap_or_default();
        let text = if !error.is_empty() {
            page.tr(error)
        } else if running {
            if state["stage"] == "test" {
                gfn_core::i18n::format(&page.tr("Testing {server} · {index}/{total}"), &[
                    ("server", &page.tr(state["server"].as_str().unwrap_or_default())),
                    ("index", &state["index"].to_string()),
                    ("total", &state["total"].to_string()),
                ])
            } else {
                page.tr("Finding Japanese servers…")
            }
        } else if let Some(best) = report["best"]["hostname"].as_str() {
            let mut text = gfn_core::i18n::format(&page.tr("Next connection: {server}\nTested {time}"), &[
                ("server", best),
                ("time", &super::local_time(report["tested_at"].as_f64().unwrap_or(0.0))),
            ]);
            if direct_connection_is_fastest(&report) {
                text.push('\n');
                text.push_str(&page.tr("Without VPN is fastest · 10s auto-off after game starts"));
            }
            text
        } else {
            page.tr("No server test yet.")
        };
        ui.add(egui::Label::new(RichText::new(text).size(11.0).color(if error.is_empty() { MUTED } else { DANGER })).wrap());
        if !error.is_empty() && report["results"].as_array().is_some_and(|r| !r.is_empty()) && report["tested_at"].is_number() {
            muted(ui, gfn_core::i18n::format(&page.tr("Previous results · {time}"), &[(
                "time",
                &super::local_time(report["tested_at"].as_f64().unwrap_or(0.0)),
            )]));
        }
        if running {
            let total = state["total"].as_f64().unwrap_or(0.0);
            let fraction = if total > 0.0 { (state["index"].as_f64().unwrap_or(0.0) - 1.0) / total } else { 0.0 };
            ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0) as f32).desired_height(6.0));
        }
        let rows = if running { state["rows"].as_array().cloned() } else { report["results"].as_array().cloned() }.unwrap_or_default();
        if rows.is_empty() {
            return;
        }
        let name_width = (ui.available_width() - 190.0).max(90.0);
        egui::Grid::new("vpn-results").num_columns(4).spacing([12.0, 5.0]).min_col_width(44.0).show(ui, |ui| {
            for title in ["Server", "Latency", "Variation", "Failed"] {
                muted(ui, page.tr(title));
            }
            ui.end_row();
            for row in &rows {
                let direct = row["kind"] == "direct";
                let hostname = row["hostname"].as_str().unwrap_or_default();
                let mut name = if direct {
                    page.tr("Without VPN")
                } else {
                    row["address"].as_str().filter(|a| !a.is_empty()).map(String::from).unwrap_or_else(|| hostname.trim_end_matches(".nordvpn.com").to_string())
                };
                if let Some(city) = row["city"].as_str().filter(|c| !direct && !c.is_empty()) {
                    name = format!("{name} · {}", page.tr(city));
                }
                let mut detail = if direct { page.tr("Direct connection") } else { format!("{hostname}\n{name}") };
                if let Some(error) = row["error"].as_str() {
                    detail = format!("{detail}\n{}", page.tr(error));
                }
                let ms = |key: &str| row[key].as_f64().map(|v| format!("{} ms", short(v))).unwrap_or_else(|| "—".into());
                let values = [name, ms("latency"), ms("variation"), format!("{}/{}", row["failures"], row["samples"])];
                for (column, value) in values.into_iter().enumerate() {
                    let label = egui::Label::new(RichText::new(value).size(11.0).color(MUTED)).truncate();
                    if column == 0 {
                        ui.allocate_ui_with_layout(egui::vec2(name_width, 16.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_min_width(name_width);
                            ui.add(label).on_hover_text(&detail);
                        });
                    } else {
                        ui.add(label).on_hover_text(&detail);
                    }
                }
                ui.end_row();
            }
        });
    }
}
