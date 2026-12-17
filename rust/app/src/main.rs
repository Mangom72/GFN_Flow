//! GFN Flow, native edition: one process that owns hotkeys, tray, detection, playback and the
//! popup. `gfn-flow manage|settings|show|toggle|quit` talks to a running daemon.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

mod control;
mod crash;
mod controller;
mod model;
mod popup;
mod tools;
mod ui;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};

use eframe::egui;
use gfn_core::detection::Sessions;
use gfn_core::history::History;
use gfn_core::library::Library;
use gfn_core::settings::Settings;
use gfn_windows::paths;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::controller::{Controller, Event, Repaint};
use crate::model::{Model, Playback, View};

const ACTIONS: [&str; 8] = ["manage", "settings", "show", "toggle", "hide", "close", "quit", "f9"];

fn fail(text: &str) -> ! {
    eprintln!("{text}");
    let title = gfn_windows::wide("GFN Flow");
    let body = gfn_windows::wide(text);
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(std::ptr::null_mut(), body.as_ptr(), title.as_ptr(), 0x10);
    }
    std::process::exit(1);
}

fn main() {
    crash::install();
    let action = std::env::args().nth(1).unwrap_or_else(|| "daemon".into());
    let action = action.trim_start_matches("--").to_string();
    if action.starts_with("click:") || action.starts_with("wheel:") || (cfg!(debug_assertions) && (action == "cloud-preview" || action.starts_with("drag:") || action.starts_with("front:") || action.starts_with("text:") || action.starts_with("key:"))) {
        std::process::exit(if control::send(&action).is_ok() { 0 } else { 1 });
    }
    if let Some(name) = action.strip_prefix("snap:") {
        let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        std::process::exit(if valid && control::send(&action).is_ok() { 0 } else { 1 });
    }
    if ACTIONS.contains(&action.as_str()) {
        if control::send(&action).is_ok() || matches!(action.as_str(), "quit" | "hide" | "close") {
            return;
        }
        run(Some(action));
    } else if action == "daemon" {
        run(None);
    } else {
        eprintln!("usage: gfn-flow [daemon|{}]", ACTIONS.join("|"));
        std::process::exit(2);
    }
}

/// One daemon per data folder: a test run (GFN_FLOW_STATE set) gets a lock of its own, so it can
/// start beside the installed app. Its control endpoint lives in its own runtime folder too.
fn instance_name() -> String {
    use std::hash::{Hash, Hasher};
    match std::env::var_os("GFN_FLOW_STATE") {
        Some(dir) => {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            dir.hash(&mut hasher);
            format!("GFNFlow.Native.Daemon.{:016x}", hasher.finish())
        }
        None => "GFNFlow.Native.Daemon".into(),
    }
}

fn run(initial: Option<String>) {
    let Some(_instance) = gfn_windows::single::acquire(&instance_name()) else {
        // The running app may still be starting: keep trying until it listens.
        let action = initial.as_deref().unwrap_or("show");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while control::send(action).is_err() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        return;
    };
    if control::running() {
        fail("GFN Flow is already running. Exit it from the tray before starting this version.");
    }
    let config = paths::config_dir();
    if let Err(error) = std::fs::create_dir_all(&config).and_then(|_| std::fs::create_dir_all(paths::state_dir())) {
        fail(&format!("GFN Flow cannot create its data folders: {error}"));
    }
    // The HUDs draw with the app font, as the GTK ones did.
    if let Some(font) = ui::asset("PretendardVariable.ttf") {
        gfn_windows::hud::use_font(&font);
    }
    controller::trace("load");
    let legacy = controller::load_legacy();
    let mut library = match Library::open(config.join("library.json"), legacy.profiles.clone()) {
        Ok(library) => library,
        Err(error) => fail(&format!("GFN Flow cannot open its macro library: {error}")),
    };
    let first_start = !config.join("settings.json").exists();
    let mut settings = Settings::load(config.join("settings.json"));
    if first_start && gfn_windows::korean_windows() {
        let _ = settings.set("language", serde_json::json!("ko"));
    }
    let shortcuts: BTreeMap<String, String> = settings.shortcuts();
    library.reserved_shortcuts = shortcuts.values().filter(|l| !l.is_empty()).cloned().collect();
    let profiles = library.detection_profiles(&legacy.profiles);
    let model = Arc::new(Mutex::new(Model {
        history: History::load(config.join("history.json")),
        sessions: Sessions::new(controller::load_attempted()),
        settings,
        library,
        legacy,
        profiles,
        game: None,
        message: model::DEFAULT_MESSAGE.into(),
        view: View::Picker,
        settings_return: View::Picker,
        visible: false,
        busy: false,
        playback: Playback::default(),
        pending: None,
        vpn: None,
        afk: Some(false),
        shortcuts,
        capture: None,
        captured: None,
        login_choice: None,
        reset_seq: 0,
        requested_view: None,
        startup_warning: false,
        recording: None,
        record_result: None,
        record_review: false,
        record_notice: None,
        vpn_panel: model::VpnPanel {
            report: tools::vpn_servers::load_report(&tools::vpn_servers::report_path()),
            ..Default::default()
        },
        discord: model::DiscordPanel::default(),
        cloud: model::CloudPanel::default(),
        visual: model::Visual::open(&config.join("library.json")),
        nav: Vec::new(),
        record_new: false,
        point_capture: None,
        captured_point: None,
        snapshot: None,
        test_clicks: Vec::new(),
        test_wheels: Vec::new(),
        test_drags: Vec::new(),
        test_keys: Vec::new(),
        chosen_file: None,
    }));
    controller::trace("window");
    let (send, receive) = mpsc::channel::<Event>();
    let ctx = egui::Context::default();
    ui::style(&ctx);
    let repaint_ctx = ctx.clone();
    let repaint: Repaint = Arc::new(move || repaint_ctx.request_repaint());
    let controller = Controller::new(model.clone(), send.clone(), receive, repaint);
    let (width, height, _) = model.lock().map(|m| m.settings.size()).unwrap_or((430, 520, 600));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GFN Flow")
            .with_inner_size([width as f32, height as f32])
            .with_visible(false)
            .with_position([-32000.0, -32000.0])
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let result = eframe::run_native_ext(
        "GFN Flow",
        options,
        Some(ctx),
        Box::new(move |cc| {
            controller::trace("created");
            if let Ok(handle) = cc.window_handle()
                && let RawWindowHandle::Win32(win32) = handle.as_raw() {
                    popup::set_handle(win32.hwnd.get() as usize);
                }
            std::thread::Builder::new().name("gfn-controller".into()).spawn(move || controller.run())?;
            if let Some(action) = initial {
                let _ = send.send(Event::Control(action));
            }
            Ok(Box::new(ui::App::new(model, send)))
        }),
    );
    if let Err(error) = result {
        fail(&format!("GFN Flow could not start its window: {error}"));
    }
}
