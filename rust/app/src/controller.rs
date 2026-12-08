//! The background controller: hotkeys, tray, control endpoint, detection, playback and tools.
//! It owns the logic of the Python app's Picker; the UI only draws the shared model and sends
//! commands back.
//!
//! Lock rule: never hold the model lock while calling into the popup window (show, hide,
//! focus); the UI thread locks the model on every frame.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use gfn_core::calibration;
use gfn_core::detection::{Game, Window, candidates, pattern_matches, session_key};
use gfn_core::library::atomic_write;
use gfn_core::profiles::{self, LegacyProfiles, Profile, detect_profile};
use gfn_core::recorder::{self, Hint};
use gfn_core::runner::{Cancel, Progress, Runner};
use gfn_core::settings::{Chord, shortcut_chord};
use gfn_core::{Error, Result};
use gfn_windows::credentials::{CredentialStore, legacy_account};
use gfn_windows::hotkeys::{CALIBRATION_CHORD, HotkeyEvent, Hotkeys};
use gfn_windows::hud::{Dot, Hud, HudContent};
use gfn_windows::input::{WinDevice, cursor_position};
use gfn_windows::recording::InputDevices;
use gfn_windows::tray::{MenuItem, Tray, TrayEvent};
use gfn_windows::window::{active_window, all_windows, gfn_process_running};
use gfn_windows::paths;
use serde_json::json;

use crate::model::{CaptureOwner, LoginChoice, Model, Outcome, Playback, RecordRequest, RecordResult, Recording, View};
use crate::popup;
use crate::tools::afk::{Afk, Scope};
use crate::tools::{elapsed_text, hotspot, restart, vpn};

const SCAN_EVERY: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(100);
const RESULT_HOLD: Duration = Duration::from_secs(3);
const DEFAULT_MESSAGE: &str = "Open a GFN game to run its macros, or open the library to create one.";

/// What the UI asks the controller to do.
#[derive(Debug, Clone)]
pub enum Command {
    Run { id: String, full: bool, account: Option<String> },
    DismissLoginChoice,
    Close,
    FocusLost,
    Show(View),
    Vpn,
    Afk,
    RestartGfn,
    CancelPending,
    Queue(String),
    Capture(Option<CaptureOwner>),
    SetShortcuts(BTreeMap<String, String>),
    LibraryChanged,
    SettingsChanged,
    AfkCompact,
    ArmRecording(RecordRequest),
    CancelRecording,
    /// The editor merged and showed the last recording.
    AcknowledgeRecording,
    Calibrate,
}

pub enum Event {
    Hotkey(HotkeyEvent),
    Tray(TrayEvent),
    Control(String),
    Ui(Command),
    Progress(Progress),
    Finished { message: String, reopen: bool, outcome: Outcome, completed: u64, utility: bool },
    VpnStatus(Option<bool>),
    RecordProgress { count: usize, hint: Option<Hint> },
    Recorded { steps: Vec<String>, reason: String },
}

/// Something that wakes the UI to draw the model again.
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

pub struct Controller {
    model: Arc<Mutex<Model>>,
    events: Sender<Event>,
    receiver: Receiver<Event>,
    repaint: Repaint,
    hotkeys: Option<Hotkeys>,
    tray: Option<Tray>,
    afk: Afk,
    playback_hud: Option<Hud>,
    afk_hud: Option<Hud>,
    record_hud: Option<Hud>,
    record_stop: Option<Arc<AtomicBool>>,
    record_stopped_at: Option<Instant>,
    calibration_hud: Option<Hud>,
    calibration_error: String,
    calibrating: bool,
    cancel: Option<Arc<Cancel>>,
    focus_hidden_at: Option<Instant>,
    last_scan: Instant,
    last_status: Option<Instant>,
    status_polling: bool,
    utility_running: bool,
    profiles_stamp: Option<SystemTime>,
    quit: bool,
}

fn state_file(name: &str) -> PathBuf {
    paths::state_dir().join(name)
}

/// Legacy profiles from profiles.ini; an empty user comes from the old Windows credential.
pub fn load_legacy() -> LegacyProfiles {
    let mut legacy = profiles::load(&paths::config_dir().join("profiles.ini"));
    for profile in &mut legacy.profiles {
        if profile.user.is_empty()
            && let Some(user) = legacy_account(&profile.credential_key) {
                profile.user = user;
            }
    }
    legacy
}

fn profiles_stamp() -> Option<SystemTime> {
    std::fs::metadata(paths::config_dir().join("profiles.ini")).and_then(|m| m.modified()).ok()
}

pub fn load_attempted() -> Vec<String> {
    std::fs::read_to_string(state_file("sessions.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

impl Controller {
    pub fn new(model: Arc<Mutex<Model>>, events: Sender<Event>, receiver: Receiver<Event>, repaint: Repaint) -> Self {
        Controller {
            model,
            events,
            receiver,
            repaint,
            hotkeys: None,
            tray: None,
            afk: Afk::default(),
            playback_hud: None,
            afk_hud: None,
            record_hud: None,
            record_stop: None,
            record_stopped_at: None,
            calibration_hud: None,
            calibration_error: String::new(),
            calibrating: false,
            cancel: None,
            focus_hidden_at: None,
            last_scan: Instant::now() - SCAN_EVERY,
            last_status: None,
            status_polling: false,
            utility_running: false,
            profiles_stamp: profiles_stamp(),
            quit: false,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn changed(&self) {
        (self.repaint)();
    }

    /// Start hotkeys, tray and endpoint, then run until Exit.
    pub fn run(mut self) {
        trace("hotkeys");
        let sink = self.events.clone();
        let shortcuts = self.lock().settings.shortcuts();
        match Hotkeys::start(shortcuts, move |event| {
            let _ = sink.send(Event::Hotkey(event));
        }) {
            Ok(hotkeys) => {
                let mut m = self.lock();
                m.shortcuts = hotkeys.shortcuts.lock().map(|s| s.clone()).unwrap_or_default();
                m.startup_warning = hotkeys.startup_warning;
                drop(m);
                eprintln!(
                    "GFN Flow ready. Registered {} hotkeys; keyboard hook: {}.",
                    hotkeys.registered_count, hotkeys.hook_installed
                );
                self.hotkeys = Some(hotkeys);
            }
            Err(error) => {
                let mut m = self.lock();
                m.shortcuts = m.settings.shortcuts();
                m.message = format!("Action stopped: {error}");
                eprintln!("Hotkeys unavailable: {error}");
            }
        }
        trace("tray start");
        let sink = self.events.clone();
        let tooltip = self.tooltip();
        match Tray::start(&tooltip, move |event| {
            let _ = sink.send(Event::Tray(event));
        }) {
            Ok(tray) => self.tray = Some(tray),
            Err(error) => eprintln!("Tray unavailable: {error}"),
        }
        let sink = self.events.clone();
        if let Err(error) = crate::control::serve(move |action| {
            let _ = sink.send(Event::Control(action));
        }) {
            eprintln!("Control endpoint unavailable: {error}");
        }
        trace("refresh chords");
        self.refresh_chords();
        trace("update tray");
        self.update_tray();
        trace("loop");
        while !self.quit {
            match self.receiver.recv_timeout(TICK) {
                Ok(event) => self.handle(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.tick();
        }
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
        for hud in [&self.playback_hud, &self.afk_hud].into_iter().flatten() {
            hud.hide();
        }
        if let Some(hotkeys) = &self.hotkeys {
            hotkeys.close();
        }
        if let Some(tray) = &self.tray {
            tray.close();
        }
        let _ = std::fs::remove_file(paths::runtime_dir().join("picker-endpoint.json"));
        std::process::exit(0);
    }

    fn tooltip(&self) -> String {
        let key = self.lock().shortcut_name("picker");
        if key.is_empty() { "GFN Flow".into() } else { format!("GFN Flow · {key}") }
    }

    fn handle(&mut self, event: Event) {
        if cfg!(debug_assertions) {
            eprintln!("event: {}", describe(&event));
        }
        match event {
            Event::Hotkey(HotkeyEvent::Action(action)) => match action.as_str() {
                "picker" => self.open(true),
                "vpn" => self.vpn_action(),
                "afk" => self.afk_action(),
                "calibrate" => self.calibrate_point(),
                "hotspot"
                    if gfn_core::detection::gfn_app_class(&active_window().window_class) => {
                        self.hotspot_action();
                    }
                _ => {}
            },
            Event::Hotkey(HotkeyEvent::Captured(chord)) => self.captured(chord),
            Event::Hotkey(HotkeyEvent::Macro { ids, address }) => self.run_shortcut_macro(&ids, &address),
            Event::Tray(TrayEvent::Activate) => {
                // Clicking the tray icon takes focus from the popup, which hides it first; that
                // click means "hide", not "open again".
                if self.focus_hidden_at.is_some_and(|at| at.elapsed() < Duration::from_millis(400)) {
                    return;
                }
                self.toggle();
            }
            Event::Tray(TrayEvent::Chosen(id)) => self.tray_chosen(&id),
            Event::Control(action) => match action.as_str() {
                "hide" => self.hide(),
                "quit" => self.quit = true,
                "close" => self.close(),
                "toggle" => self.toggle(),
                "manage" => self.show_view(View::Studio),
                "settings" => self.show_view(View::Settings),
                "f9" => self.open(true),
                "show" => self.open(false),
                other => {
                    if let Some(text) = other.strip_prefix("front:").filter(|_| cfg!(debug_assertions)) {
                        // Test aid: bring the first window whose title contains `text` to the front.
                        if let Some(hwnd) = all_windows(false)
                            .iter()
                            .find(|w| if text == "game" { w.is_gfn_session() } else { w.title.contains(text) })
                            .and_then(|w| gfn_windows::window::hwnd_of(&w.address))
                        {
                            eprintln!("front: {}", gfn_windows::window::bring_to_front(hwnd));
                        }
                    } else if let Some(name) = other.strip_prefix("snap:") {
                        self.lock().snapshot = Some(name.to_string());
                        self.changed();
                    } else if let Some((x, y)) = other.strip_prefix("click:").and_then(|p| p.split_once(','))
                        && let (Ok(x), Ok(y)) = (x.parse(), y.parse()) {
                            self.lock().test_clicks.push((x, y));
                            self.changed();
                        }
                }
            },
            Event::Ui(command) => self.command(command),
            Event::Progress(progress) => self.progress(progress),
            Event::Finished { message, reopen, outcome, completed, utility } => {
                self.finished(message, reopen, outcome, completed, utility)
            }
            Event::RecordProgress { count, hint } => {
                if let Some(Recording::Running { count: c, hint: h, .. }) = &mut self.lock().recording {
                    *c = count;
                    *h = hint;
                }
                self.update_record_hud();
            }
            Event::Recorded { steps, reason } => self.recorded(steps, reason),
            Event::VpnStatus(status) => {
                self.status_polling = false;
                let mut m = self.lock();
                if !m.busy || !self.utility_running {
                    m.vpn = status;
                }
                drop(m);
                self.update_tray();
                self.changed();
            }
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Run { id, full, account } => {
                self.lock().login_choice = None;
                self.run_macro(&id, full, account);
            }
            Command::DismissLoginChoice => {
                self.lock().login_choice = None;
                self.changed();
            }
            Command::Close => self.close(),
            Command::FocusLost => {
                let capturing = self.lock().capture.is_some();
                if popup::is_visible() && !capturing {
                    self.focus_hidden_at = Some(Instant::now());
                    self.hide();
                }
            }
            Command::Show(view) => self.show_view(view),
            Command::Vpn => self.vpn_action(),
            Command::Afk => self.afk_action(),
            Command::RestartGfn => self.launch_utility(|| restart::restart_gfn().map(|_| "GeForce NOW restarted.".into())),
            Command::CancelPending => {
                let mut m = self.lock();
                m.pending = None;
                m.message = "Queued action cancelled.".into();
                drop(m);
                self.changed();
            }
            Command::Queue(id) => {
                let mut m = self.lock();
                m.pending = Some(id);
                m.message = "Queued. Focus the matching game and press F9 to run it.".into();
                drop(m);
                self.changed();
            }
            Command::Capture(owner) => {
                let mut m = self.lock();
                m.capture = owner.clone();
                m.captured = None;
                drop(m);
                if let Some(hotkeys) = &self.hotkeys {
                    hotkeys.shared.capturing.store(owner.is_some(), std::sync::atomic::Ordering::SeqCst);
                }
                self.changed();
            }
            Command::SetShortcuts(shortcuts) => self.set_shortcuts(shortcuts),
            Command::LibraryChanged => {
                self.refresh_chords();
                self.scan();
                self.changed();
            }
            Command::SettingsChanged => {
                let (view, visible) = {
                    let m = self.lock();
                    (m.view, popup::is_visible())
                };
                if visible {
                    let (width, height) = self.size_for(view);
                    popup::resize(width, height);
                }
                if let Some(tray) = &self.tray {
                    tray.set_tooltip(&self.tooltip());
                }
                self.update_tray();
                self.changed();
            }
            Command::AfkCompact => self.toggle_afk_compact(),
            Command::ArmRecording(request) => self.arm_recording(request),
            Command::CancelRecording => self.cancel_recording(),
            Command::AcknowledgeRecording => self.lock().record_review = false,
            Command::Calibrate => self.calibrate_action(),
        }
    }

    fn tray_chosen(&mut self, id: &str) {
        match id {
            "open" => self.open(false),
            "hide" => self.close(),
            "stop" => self.open(true),
            "studio" => self.show_view(View::Studio),
            "settings" => self.show_view(View::Settings),
            "afk" => self.afk_action(),
            "vpn" => self.vpn_action(),
            "hotspot" => self.hotspot_action(),
            "exit" => self.quit = true,
            _ => {}
        }
    }

    // ----- detection -----

    fn persist(m: &Model) {
        let attempted: Vec<&String> = m.sessions.attempted.iter().collect();
        let _ = std::fs::create_dir_all(paths::state_dir());
        let _ = atomic_write(&state_file("sessions.json"), &json!(attempted));
    }

    fn scan(&mut self) {
        self.last_scan = Instant::now();
        let stamp = profiles_stamp();
        let reload = stamp != self.profiles_stamp;
        self.profiles_stamp = stamp;
        let legacy = reload.then(load_legacy);
        let windows = all_windows(false);
        let mut guard = self.lock();
        let m = &mut *guard;
        if let Some(legacy) = legacy {
            m.legacy = legacy;
        }
        m.library.source_profiles = m.legacy.profiles.clone();
        m.profiles = m.library.detection_profiles(&m.legacy.profiles);
        let found: Vec<Game> = candidates(&windows, &m.profiles).into_values().collect();
        match m.library.remember_detected(&found) {
            Ok(true) => m.profiles = m.library.detection_profiles(&m.profiles),
            Ok(false) => {}
            Err(error) => {
                m.message = format!("Detection unavailable: {error}");
                return;
            }
        }
        let previous = m.sessions.attempted.clone();
        let library = &m.library;
        let blocked = |game: &Game| library.window_is_blocked(&game.0, game.1.as_ref());
        m.sessions.update(&windows, &m.profiles, Some(&blocked));
        if previous != m.sessions.attempted {
            Self::persist(m);
        }
        if let (Some(game), false) = (&m.game, m.busy) {
            let current = m.sessions.games.get(&game.0.address);
            if current.is_none_or(|c| session_key(&c.0, c.1.as_ref()) != session_key(&game.0, game.1.as_ref())) {
                m.game = None;
                m.message = "Game session changed. Press F9 in the game to select it.".into();
                m.login_choice = None;
                drop(guard);
                self.changed();
            }
        }
    }

    fn can_open_on_f9(m: &Model, active: &Window) -> bool {
        match m.settings.str("f9_scope") {
            "always" => true,
            "focused" => active.is_gfn_window(),
            "running" => active.is_gfn_window() || gfn_process_running(),
            _ => {
                if m.sessions.games.values().any(|(w, _)| w.is_gfn_window()) {
                    return true;
                }
                let windows = all_windows(true);
                candidates(&windows, &m.profiles)
                    .values()
                    .any(|(w, p)| w.is_gfn_window() && !m.library.window_is_blocked(w, p.as_ref()))
            }
        }
    }

    // ----- popup -----

    fn size_for(&self, view: View) -> (i32, i32) {
        let (width, picker, library) = self.lock().settings.size();
        match view {
            View::Picker => (width, picker),
            View::Studio | View::Settings => (width.max(430), library),
        }
    }

    fn show_popup(&mut self) {
        let view = {
            let mut m = self.lock();
            m.visible = true;
            m.view
        };
        let (width, height) = self.size_for(view);
        if let Some(hud) = &self.afk_hud {
            hud.hide();
        }
        popup::show(width, height);
        self.poll_status();
        self.changed();
    }

    fn hide(&mut self) {
        {
            let mut m = self.lock();
            m.visible = false;
            m.login_choice = None;
            if m.capture.take().is_some()
                && let Some(hotkeys) = &self.hotkeys {
                    hotkeys.shared.capturing.store(false, std::sync::atomic::Ordering::SeqCst);
                }
        }
        popup::hide();
        self.changed();
    }

    /// Hide and go back to the first page next time.
    fn close(&mut self) {
        self.hide();
        let mut m = self.lock();
        m.view = View::Picker;
        m.requested_view = Some(View::Picker);
        m.reset_seq += 1;
    }

    fn show_view(&mut self, view: View) {
        if self.lock().busy && view != View::Picker {
            return;
        }
        if !popup::is_visible() {
            self.open(false);
            if !popup::is_visible() {
                return;
            }
        }
        {
            let mut m = self.lock();
            m.view = view;
            m.requested_view = Some(view);
        }
        let (width, height) = self.size_for(view);
        popup::resize(width, height);
        gfn_windows::window::bring_to_front(popup::handle().unwrap_or(std::ptr::null_mut()));
        self.changed();
    }

    fn toggle(&mut self) {
        let busy = self.lock().busy;
        if busy {
            self.open(true); // Stops the running macro.
        } else if popup::is_visible() {
            self.close();
        } else {
            self.open(false);
        }
    }

    /// F9 (auto) or an explicit open: the Python app's open().
    fn open(&mut self, auto: bool) {
        if auto && self.lock().login_choice.is_some() {
            self.hide();
            return;
        }
        if let Some(stop) = &self.record_stop {
            stop.store(true, Ordering::SeqCst);
            return;
        }
        if self.lock().record_review {
            self.show_studio();
            return;
        }
        if auto && self.record_stopped_at.is_some_and(|at| at.elapsed() < Duration::from_millis(300)) {
            return; // A late stop key must never become an automatic login.
        }
        if self.lock().busy {
            if auto
                && let Some(cancel) = &self.cancel {
                    cancel.cancel();
                }
            return;
        }
        if auto && calibration::cancel(&state_file("calibration.json")) {
            self.calibration_error.clear();
            self.lock().message = "Calibration cancelled.".into();
            self.update_calibration_hud();
            self.changed();
            return;
        }
        let was_visible = popup::is_visible();
        if auto && was_visible && self.lock().armed() {
            self.hide(); // F9 returns input to the game; a later F9 starts capture.
            return;
        }
        self.scan();
        let active = active_window();
        enum Next {
            Hide,
            Nothing,
            Show,
            Studio,
            Record(RecordRequest),
            Run(String, bool),
            Login,
        }
        let next = {
            let mut guard = self.lock();
            let m = &mut *guard;
            let f9_allowed = !auto || m.settings.str("f9_scope") == "always" || Self::can_open_on_f9(m, &active);
            if !f9_allowed {
                if was_visible { Next::Hide } else { Next::Nothing }
            } else {
                m.game = m.sessions.select(&active);
                let focused_game = m.game.as_ref().is_some_and(|g| g.0.address == active.address);
                if let Some(Recording::Armed(request)) = m.recording.clone() {
                    if auto && focused_game && request.matches(&active) {
                        Next::Record(request)
                    } else {
                        if auto {
                            m.record_notice = Some("Focus the matching game and press F9 to start recording.".into());
                        }
                        Next::Studio
                    }
                } else if auto && m.pending.is_some() {
                    let id = m.pending.clone().unwrap_or_default();
                    let ready = m.library.get(&id).is_some_and(|mac| {
                        !mac.hidden && mac.enabled && focused_game && m.library.matching(&active.title, false).iter().any(|x| x.id == id)
                    });
                    if ready {
                        m.pending = None;
                        Next::Run(id, false)
                    } else {
                        m.message = "Queued macro needs its matching game focused. Open that game and press F9.".into();
                        Next::Show
                    }
                } else {
                    let first_login = m.settings.bool("first_f9");
                    let mut next = None;
                    if auto && first_login && focused_game {
                        let game = m.game.clone();
                        if let (Some(automatic), Some(game)) = (m.library.auto_for(&active.title), game.as_ref())
                            && !m.sessions.attempted.contains(&session_key(&game.0, game.1.as_ref())) {
                                if game.1.is_some() && !m.library.login_choices(automatic).is_empty() {
                                    next = Some(Next::Login);
                                } else if m.sessions.claim_first(Some(game)) {
                                    Self::persist(m);
                                    next = Some(Next::Login);
                                }
                            }
                    }
                    if let Some(next) = next {
                        next
                    } else if was_visible && auto {
                        Next::Hide
                    } else {
                        m.message = if let Some(game) = &m.game {
                            if !first_login {
                                "Choose a macro to run for this game.".into()
                            } else if m.library.auto_for(&game.0.title).is_none() {
                                "No first-F9 login is enabled for this game. Choose a macro or open the library.".into()
                            } else if m.sessions.attempted.contains(&session_key(&game.0, game.1.as_ref())) {
                                "Auto login already attempted. You can rerun it below.".into()
                            } else {
                                "Focus this game and press F9 to run its first auto login.".into()
                            }
                        } else if active.is_gfn_idle() {
                            "GFN launcher detected. Start a game or use VPN below.".into()
                        } else if m.message.starts_with("Action stopped:") || m.message.ends_with("F9 now opens the list.") {
                            m.message.clone()
                        } else {
                            DEFAULT_MESSAGE.into()
                        };
                        Next::Show
                    }
                }
            }
        };
        match next {
            Next::Hide => self.hide(),
            Next::Nothing => {}
            Next::Show => self.show_popup(),
            Next::Studio => self.show_studio(),
            Next::Record(request) => self.start_recording(request),
            Next::Run(id, full) => self.run_macro(&id, full, None),
            Next::Login => self.run_login(false),
        }
    }

    /// Open the popup on Macro Studio (the editor keeps its draft).
    fn show_studio(&mut self) {
        {
            let mut m = self.lock();
            m.view = View::Studio;
            m.requested_view = Some(View::Studio);
        }
        self.show_popup();
        gfn_windows::window::bring_to_front(popup::handle().unwrap_or(std::ptr::null_mut()));
    }

    // ----- recording -----

    fn set_macro_blocked(&self, blocked: bool) {
        if let Some(hotkeys) = &self.hotkeys {
            hotkeys.shared.macro_blocked.store(blocked, Ordering::SeqCst);
        }
    }

    fn arm_recording(&mut self, request: RecordRequest) {
        {
            let mut m = self.lock();
            if m.busy {
                m.record_notice = Some("Stop playback before recording.".into());
                drop(m);
                self.changed();
                return;
            }
            m.pending = None;
            m.recording = Some(Recording::Armed(request));
            m.message = "Recording armed. Focus the matching game and press F9 to start. Press F9 again to stop.".into();
        }
        self.set_macro_blocked(true);
        self.hide();
        self.update_record_hud();
        self.update_tray();
    }

    fn cancel_recording(&mut self) {
        let cancelled = {
            let mut m = self.lock();
            let armed = m.armed();
            if armed {
                m.recording = None;
            }
            armed
        };
        if cancelled {
            self.set_macro_blocked(false);
            if let Some(hud) = &self.record_hud {
                hud.hide();
            }
            self.changed();
        }
    }

    fn start_recording(&mut self, request: RecordRequest) {
        let (profiles, game, ignored) = {
            let m = self.lock();
            let mut ignored: HashSet<Chord> = m.app_shortcuts().iter().filter_map(|l| shortcut_chord(l)).collect();
            ignored.insert(CALIBRATION_CHORD);
            (m.profiles.clone(), m.game.clone(), ignored)
        };
        let Some(game) = game else { return };
        if let Err(error) = Self::verify_target(&profiles, Some(&game)) {
            let message = format!("Action stopped: {error}");
            {
                let mut m = self.lock();
                m.record_notice = Some(message.clone());
                m.message = message;
            }
            self.show_studio();
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.record_stop = Some(stop.clone());
        {
            let mut m = self.lock();
            m.busy = true;
            m.recording = Some(Recording::Running { request: request.clone(), started: Instant::now(), count: 0, hint: None });
        }
        if popup::is_visible() {
            self.hide();
        }
        self.update_record_hud();
        self.update_tray();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let options = recorder::Options {
                keyboard: request.keyboard,
                mouse: request.mouse,
                capacity: request.capacity,
                reserved_keys: Vec::new(),
            };
            let verify = || {
                let active = Self::verify_target(&profiles, Some(&game))?;
                if !request.matches(&active) {
                    return Err(Error::msg("Game changed."));
                }
                Ok(active)
            };
            let point = |window: &Window| {
                cursor_position().ok().and_then(|c| recorder::reference_point(window, request.width, request.height, c))
            };
            let progress_events = events.clone();
            let (steps, reason) = recorder::record(
                &options,
                &stop,
                |keyboard, mouse| Ok(Box::new(InputDevices::open(keyboard, mouse, ignored)?) as Box<dyn recorder::Source>),
                verify,
                point,
                |count, _elapsed, hint| {
                    let _ = progress_events.send(Event::RecordProgress { count, hint });
                },
            );
            let _ = events.send(Event::Recorded { steps, reason });
        });
    }

    fn recorded(&mut self, steps: Vec<String>, reason: String) {
        let explicit = self.record_stop.take().is_some_and(|stop| stop.load(Ordering::SeqCst));
        self.record_stopped_at = Some(Instant::now());
        self.set_macro_blocked(false);
        if let Some(hud) = &self.record_hud {
            hud.hide();
        }
        {
            let mut m = self.lock();
            m.busy = false;
            m.message = reason.clone();
            if let Some(Recording::Running { request, .. }) = m.recording.take() {
                m.record_result = Some(RecordResult { steps, reason, request });
                m.record_review = true;
            }
        }
        self.update_tray();
        // Focus, device and limit stops keep the draft ready without opening over another
        // app; the next F9 opens the review.
        if explicit {
            self.show_studio();
        }
        self.changed();
    }

    fn record_content(&self) -> Option<(HudContent, Option<Window>)> {
        let m = self.lock();
        let key = m.shortcut_name("picker");
        let anchor = m.game.as_ref().map(|g| g.0.clone());
        let content = match m.recording.as_ref()? {
            Recording::Armed(_) => {
                let count = i18n_format(&m.tr("Press {key} in the game to start recording"), &[("key", key.clone())]);
                let detail = m.tr("The game window must be in front.");
                HudContent {
                    dot: Dot::Record,
                    clock: String::new(),
                    tooltip: format!("{count} {detail}"),
                    count,
                    key: String::new(),
                    stats: Vec::new(),
                    detail,
                    compact: false,
                    width: 300,
                }
            }
            Recording::Running { started, count, hint, .. } => {
                let elapsed = elapsed_text(started.elapsed().as_secs());
                let source = if *count == 1 { "{count} action" } else { "{count} actions" };
                let detail = match hint {
                    None => m.tr("Waiting for input"),
                    Some((template, values)) => {
                        let values: Vec<(&str, String)> = values
                            .iter()
                            .map(|(k, v)| (k.as_str(), if k == "button" { m.tr(v) } else { v.clone() }))
                            .collect();
                        i18n_format(&m.tr(template), &values)
                    }
                };
                HudContent {
                    dot: Dot::Record,
                    clock: elapsed.clone(),
                    count: i18n_format(&m.tr(source), &[("count", count.to_string())]),
                    key,
                    stats: Vec::new(),
                    detail,
                    compact: false,
                    width: 260,
                    tooltip: i18n_format(&m.tr("{elapsed} elapsed, {count} actions. Press F9 to stop recording."), &[
                        ("elapsed", elapsed),
                        ("count", count.to_string()),
                    ]),
                }
            }
        };
        Some((content, anchor))
    }

    fn update_record_hud(&mut self) {
        let Some((content, anchor)) = self.record_content() else { return };
        if cfg!(debug_assertions) {
            eprintln!("hud record: {} | {} | anchor {}", content.count, content.detail, anchor.is_some());
        }
        if self.record_hud.is_none() {
            self.record_hud = Hud::new("Recording progress", false);
        }
        let Some(hud) = &self.record_hud else { return };
        if hud.is_visible() {
            hud.update(content);
        } else if let Some(game) = anchor {
            hud.show(content, (game.x, game.y, game.width, game.height));
        }
    }

    // ----- login calibration -----

    fn calibrate_action(&mut self) {
        let game = {
            let m = self.lock();
            if m.busy {
                return;
            }
            m.game.as_ref().map(|g| g.0.clone())
        };
        let Some(game) = game else { return };
        self.calibration_error.clear();
        let result = all_windows(false)
            .into_iter()
            .find(|w| w.address == game.address && w.title == game.title && w.is_gfn_session())
            .ok_or_else(|| Error::msg("Focus the game you want to calibrate and try again."))
            .and_then(|window| calibration::start(&load_legacy().profiles, &window, &state_file("calibration.json")));
        match result {
            Ok(()) => {
                self.lock().message = "Calibration started".into();
                self.hide();
            }
            Err(error) => {
                self.lock().message = format!("Action stopped: {error}");
                self.changed();
            }
        }
        self.update_calibration_hud();
    }

    /// Ctrl+Alt+Space: record the pointer as the next calibration point.
    fn calibrate_point(&mut self) {
        let path = state_file("calibration.json");
        if self.lock().busy || calibration::progress(&path).is_none() {
            return;
        }
        let current = active_window();
        let cursor = cursor_position().unwrap_or_default();
        let profiles = self.lock().legacy.profiles.clone();
        match calibration::capture(&profiles, &path, &paths::config_dir().join("profiles.ini"), &current, cursor) {
            Err(error) => {
                self.calibration_error = error.to_string();
                self.lock().message = error.to_string();
            }
            Ok(complete) => {
                self.calibration_error.clear();
                if complete {
                    self.scan();
                    self.lock().message = "Calibration saved.".into();
                }
            }
        }
        self.update_calibration_hud();
        self.changed();
    }

    /// Show the next point's instructions over the game being calibrated.
    fn update_calibration_hud(&mut self) {
        let progress = calibration::progress(&state_file("calibration.json"));
        let was = std::mem::replace(&mut self.calibrating, progress.is_some());
        if let Some(tray) = &self.tray {
            if let Some((_, step, total, _)) = &progress {
                let heading = i18n_format(&self.lock().tr("Login calibration {step}/{total}"), &[
                    ("step", step.to_string()),
                    ("total", total.to_string()),
                ]);
                tray.set_tooltip(&format!("{heading} · Ctrl+Alt+Space"));
            } else if was {
                tray.set_tooltip(&self.tooltip());
            }
        }
        let window = active_window();
        let Some((address, step, total, label)) = progress.filter(|p| p.0 == window.address && !popup::is_visible()) else {
            if let Some(hud) = &self.calibration_hud {
                hud.hide();
            }
            return;
        };
        let _ = address;
        let content = {
            let m = self.lock();
            let heading = i18n_format(&m.tr("Login calibration {step}/{total}"), &[("step", step.to_string()), ("total", total.to_string())]);
            let target = label
                .filter(|_| m.settings.language() == "ko")
                .map(String::from)
                .unwrap_or_else(|| i18n_format(&m.tr("click position {step}"), &[("step", step.to_string())]));
            let detail = if self.calibration_error.is_empty() {
                i18n_format(&m.tr("Point at {target}, then press Ctrl+Alt+Space."), &[("target", target)])
            } else {
                m.tr(&self.calibration_error)
            };
            HudContent {
                dot: Dot::Mouse,
                clock: String::new(),
                tooltip: format!("{heading}. {detail}"),
                count: heading,
                key: String::new(),
                stats: vec![m.tr("F9 cancels calibration.")],
                detail,
                compact: false,
                width: 270,
            }
        };
        if cfg!(debug_assertions) {
            eprintln!("hud calibration: {} | {}", content.count, content.detail);
        }
        if self.calibration_hud.is_none() {
            self.calibration_hud = Hud::new("Login calibration", false);
        }
        if let Some(hud) = &self.calibration_hud {
            if hud.is_visible() {
                hud.update(content);
            } else {
                hud.show(content, (window.x, window.y, window.width, window.height));
            }
        }
    }

    fn run_login(&mut self, full: bool) {
        let id = {
            let m = self.lock();
            let Some(game) = &m.game else { return };
            m.library
                .auto_for(&game.0.title)
                .or_else(|| m.library.matching(&game.0.title, false).into_iter().find(|x| x.kind == "login"))
                .map(|x| x.id.clone())
        };
        if let Some(id) = id {
            self.run_macro(&id, full, None);
        }
    }

    // ----- playback -----

    fn verify_target(profiles: &[Profile], game: Option<&Game>) -> Result<Window> {
        let Some(game) = game else { return Err(Error::msg("No game selected.")) };
        let active = active_window();
        let detected = detect_profile(profiles, &active.title);
        if session_key(&active, detected) != session_key(&game.0, game.1.as_ref()) {
            return Err(Error::msg("Focus the detected game and try again. No input was sent."));
        }
        if !gfn_core::detection::gfn_app_class(&active.window_class) {
            return Err(Error::msg("Selected window is no longer a GFN game."));
        }
        Ok(active)
    }

    fn run_shortcut_macro(&mut self, ids: &[String], address: &str) {
        {
            let m = self.lock();
            if m.busy || m.login_choice.is_some() {
                return;
            }
        }
        let active = active_window();
        if active.address != address || !active.is_gfn_session() {
            return;
        }
        let id = {
            let m = self.lock();
            m.library.matching(&active.title, false).into_iter().find(|x| ids.contains(&x.id)).map(|x| x.id.clone())
        };
        let Some(id) = id else { return };
        self.scan();
        let selected = {
            let mut m = self.lock();
            m.game = m.sessions.select(&active);
            m.game.as_ref().is_some_and(|g| g.0.address == address)
        };
        if selected {
            if popup::is_visible() {
                self.hide();
            }
            self.run_macro(&id, false, None);
        }
    }

    fn run_macro(&mut self, id: &str, full: bool, account: Option<String>) {
        let prepared = {
            let mut guard = self.lock();
            let m = &mut *guard;
            let Some(mac) = m.library.get(id).cloned() else { return };
            if m.busy || mac.hidden || !mac.enabled {
                return;
            }
            let game = m.game.clone();
            if game.is_some() && account.is_none() {
                let choices = m.library.login_choices(&mac);
                if !choices.is_empty() {
                    m.login_choice = Some(LoginChoice { macro_id: mac.id.clone(), full, choices });
                    drop(guard);
                    if !popup::is_visible() {
                        self.show_popup();
                    }
                    self.changed();
                    return;
                }
            }
            if mac.is_login() && m.sessions.claim_first(game.as_ref()) {
                Self::persist(m);
            }
            let with_account = !mac.source_profile.is_empty() || mac.steps.iter().any(|s| s == "id");
            let profile = m.library.resolved_profile(&CredentialStore, &mac, with_account, account.as_deref());
            let total = if mac.is_login() && !full && mac.login_limit > 0 { mac.login_limit as usize } else { mac.steps.len() };
            m.busy = true;
            m.playback = Playback {
                running: true,
                id: mac.id.clone(),
                name: mac.name.clone(),
                total,
                repeat: 1,
                repeats: mac.repeat.max(1),
                action: "",
                ..Playback::default()
            };
            m.message = format!("{}: action 0/{total}, repeat 1/{}. ", mac.name, mac.repeat.max(1)) + &m.tr("F9 stops playback.");
            let reopen = !mac.is_login() && m.settings.bool("reopen_after_macro");
            let type_delay = m.legacy.setting("TypeDelay", 20);
            let step_delay = m.legacy.setting("StepDelay", 15);
            (mac, game, m.profiles.clone(), profile, reopen, type_delay, step_delay)
        };
        let (mac, game, profiles, profile, reopen, type_delay, step_delay) = prepared;
        if let Some(hotkeys) = &self.hotkeys {
            hotkeys.shared.macro_blocked.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        // Release the popup before any game input or focus-sensitive work.
        self.hide();
        if let Some(game) = &game {
            self.show_playback_hud(&game.0);
        }
        let cancel = Cancel::new();
        self.cancel = Some(cancel.clone());
        let events = self.events.clone();
        let spawned = std::thread::Builder::new().name("gfn-playback".into()).spawn(move || {
            let device = WinDevice;
            let progress_events = events.clone();
            let mut runner = Runner::new(
                &device,
                || Self::verify_target(&profiles, game.as_ref()),
                move |progress| {
                    let _ = progress_events.send(Event::Progress(progress));
                },
                cancel,
            );
            let result = (|| {
                let active = Self::verify_target(&profiles, game.as_ref())?;
                if !pattern_matches(&mac.title_re, &active.title) {
                    return Err(Error::msg("This macro does not match the focused game."));
                }
                let profile = profile?;
                runner.run(&mac, &profile, &CredentialStore, type_delay, step_delay, full)
            })();
            let (message, outcome, reopen) = match result {
                Ok(()) => (format!("{} completed. F9 now opens the list.", mac.name), Outcome::Completed, reopen),
                Err(Error::Cancelled) => (format!("Action stopped: {}", Error::Cancelled), Outcome::Cancelled, true),
                Err(error) => (format!("Action stopped: {error}"), Outcome::Failed, true),
            };
            let _ = events.send(Event::Finished { message, reopen, outcome, completed: runner.completed, utility: false });
        });
        if let Err(error) = spawned {
            self.finished(format!("Action stopped: {error}"), true, Outcome::Failed, 0, false);
        }
    }

    fn progress(&mut self, progress: Progress) {
        let mut m = self.lock();
        if !m.playback.running {
            return;
        }
        let p = &mut m.playback;
        p.step = progress.index;
        p.total = progress.total;
        p.repeat = progress.iteration;
        p.repeats = progress.repeat;
        p.action = progress.action;
        // Progress is emitted before an action begins, not after it completes.
        p.completed = ((progress.iteration.max(1) - 1) as u64) * progress.total as u64 + progress.index.saturating_sub(1) as u64;
        let message = format!("{}: action {}/{}, repeat {}/{}. ", p.name, p.step, p.total, p.repeat, p.repeats);
        m.message = message + &m.tr("F9 stops playback.");
        drop(m);
        self.update_playback_hud();
        self.changed();
    }

    fn finished(&mut self, message: String, reopen: bool, outcome: Outcome, completed: u64, utility: bool) {
        if utility {
            self.utility_running = false;
            let mut m = self.lock();
            m.busy = false;
            m.message = message;
            drop(m);
            self.poll_status();
            self.update_tray();
            self.changed();
            return;
        }
        self.cancel = None;
        if let Some(hotkeys) = &self.hotkeys {
            hotkeys.shared.macro_blocked.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        {
            let mut m = self.lock();
            let total = (m.playback.total as u64) * (m.playback.repeats.max(1) as u64);
            m.playback.running = false;
            m.playback.outcome = Some(outcome);
            m.playback.finished_at = Some(Instant::now());
            m.playback.completed = if outcome == Outcome::Completed {
                m.playback.step = m.playback.total;
                m.playback.repeat = m.playback.repeats;
                total
            } else {
                completed.min(total)
            };
            let elapsed = m.playback.started.elapsed().as_secs_f64();
            let (id, name) = (m.playback.id.clone(), m.playback.name.clone());
            let _ = m.history.record(&id, &name, outcome.history_status(), elapsed, completed);
            m.busy = false;
            m.message = message;
        }
        self.update_playback_hud();
        self.scan();
        self.update_tray();
        if reopen {
            self.show_popup();
        }
        self.changed();
    }

    // ----- tools -----

    /// Run `work` in the background with the popup kept open (VPN, hotspot, restart).
    fn launch_utility(&mut self, work: impl FnOnce() -> Result<String> + Send + 'static) {
        {
            let mut m = self.lock();
            if m.busy {
                return;
            }
            m.busy = true;
        }
        self.utility_running = true;
        self.changed();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let (message, outcome) = match work() {
                Ok(message) => (message, Outcome::Completed),
                Err(error) => (format!("Action stopped: {error}"), Outcome::Failed),
            };
            let _ = events.send(Event::Finished { message, reopen: true, outcome, completed: 0, utility: true });
        });
    }

    fn vpn_action(&mut self) {
        self.launch_utility(|| match vpn::toggle()? {
            true => Ok("VPN action completed".into()),
            false => Err(Error::msg("Another VPN or macro action is running.")),
        });
    }

    fn hotspot_action(&mut self) {
        self.launch_utility(|| hotspot::toggle().map(|_| "Mobile Hotspot toggled.".into()));
    }

    fn afk_action(&mut self) {
        let active = self.afk.toggle();
        {
            let mut m = self.lock();
            m.afk = Some(active);
            m.message = "Anti-AFK toggled".into();
        }
        self.update_tray();
        self.changed();
    }

    fn toggle_afk_compact(&mut self) {
        let mut m = self.lock();
        let compact = !m.settings.bool("afk_compact");
        let _ = m.settings.set("afk_compact", json!(compact));
        drop(m);
        self.update_afk_hud();
    }

    fn poll_status(&mut self) {
        if self.status_polling {
            return;
        }
        self.status_polling = true;
        self.last_status = Some(Instant::now());
        let events = self.events.clone();
        std::thread::spawn(move || {
            let _ = events.send(Event::VpnStatus(vpn::status()));
        });
    }

    // ----- shortcuts -----

    fn captured(&mut self, chord: Chord) {
        let mut m = self.lock();
        if m.capture.is_some() {
            m.captured = Some(chord);
            drop(m);
            self.changed();
        }
    }

    fn set_shortcuts(&mut self, shortcuts: BTreeMap<String, String>) {
        let result = match &self.hotkeys {
            Some(hotkeys) => hotkeys.change(&shortcuts).map(|_| hotkeys.shortcuts.lock().map(|s| s.clone()).unwrap_or_default()),
            None => Err(Error::msg("The shortcut listener is unavailable.")),
        };
        {
            let mut m = self.lock();
            match result {
                Ok(effective) => {
                    m.shortcuts = effective;
                    m.message = "Shortcuts saved.".into();
                }
                Err(error) => m.message = format!("Action stopped: {error}"),
            }
            let reserved = m.app_shortcuts();
            m.library.reserved_shortcuts = reserved;
        }
        if let Some(tray) = &self.tray {
            tray.set_tooltip(&self.tooltip());
        }
        self.refresh_chords();
        self.update_tray();
        self.changed();
    }

    /// Give the keyboard hook the current macro keys: {chord: [(title pattern, macro id)]}.
    fn refresh_chords(&self) {
        let Some(hotkeys) = &self.hotkeys else { return };
        let mut chords: HashMap<Chord, Vec<(String, String)>> = HashMap::new();
        for mac in self.lock().library.macros() {
            if mac.shortcut.is_empty() || !mac.enabled || mac.hidden {
                continue;
            }
            if let Some(chord) = shortcut_chord(&mac.shortcut) {
                chords.entry(chord).or_default().push((mac.title_re.clone(), mac.id.clone()));
            }
        }
        hotkeys.set_macro_chords(chords);
    }

    // ----- tray -----

    fn update_tray(&self) {
        let Some(tray) = &self.tray else { return };
        let gfn = !all_windows(true).is_empty();
        let visible = popup::is_visible();
        let m = self.lock();
        let shown = visible && !m.busy;
        let afk = self.afk.active();
        let tr = |text: &str| m.tr(text);
        let (first_id, first_label) = if m.busy && !self.utility_running {
            ("stop", "Open GFN Flow")
        } else if shown {
            ("hide", "Hide GFN Flow")
        } else {
            ("open", "Open GFN Flow")
        };
        let mut first = MenuItem::new(first_id, tr(first_label));
        first.shortcut = m.shortcut_name("picker");
        first.default = true;
        let mut afk_item = MenuItem::new("afk", tr("Anti-AFK"));
        afk_item.shortcut = m.shortcut_name("afk");
        afk_item.checked = afk;
        afk_item.enabled = (afk || gfn) && !m.busy;
        let mut vpn_item = MenuItem::new("vpn", tr("VPN"));
        vpn_item.shortcut = m.shortcut_name("vpn");
        vpn_item.checked = m.vpn == Some(true);
        vpn_item.enabled = m.vpn.is_some() && !m.busy;
        let mut hotspot_item = MenuItem::new("hotspot", tr("Mobile Hotspot"));
        hotspot_item.shortcut = m.shortcut_name("hotspot");
        hotspot_item.enabled = !m.busy;
        tray.set_menu(vec![
            first,
            MenuItem::new("studio", tr("Macro Studio")),
            MenuItem::new("settings", tr("Settings")),
            MenuItem::separator(),
            afk_item,
            vpn_item,
            hotspot_item,
            MenuItem::separator(),
            MenuItem::new("exit", tr("Exit")),
        ]);
    }

    // ----- HUDs -----

    fn show_playback_hud(&mut self, game: &Window) {
        if self.playback_hud.is_none() {
            self.playback_hud = Hud::new("Playback progress", false);
        }
        let content = self.playback_content();
        if let Some(hud) = &self.playback_hud {
            hud.show(content, (game.x, game.y, game.width, game.height));
        }
    }

    fn playback_content(&self) -> HudContent {
        let m = self.lock();
        let p = &m.playback;
        let total = p.total as u64 * p.repeats.max(1) as u64;
        let percent = if total > 0 { p.completed * 100 / total } else { 0 };
        let seconds = p.finished_at.unwrap_or_else(Instant::now).saturating_duration_since(p.started).as_secs();
        let elapsed = elapsed_text(seconds);
        let action = match p.outcome {
            Some(Outcome::Completed) => "Completed",
            Some(Outcome::Cancelled) => "Cancelled",
            Some(Outcome::Failed) => "Failed",
            None => action_label(p.action),
        };
        let action = m.tr(action);
        let mut tooltip = i18n_format(&m.tr("{elapsed} elapsed. {percent}% complete ({done}/{total})."), &[
            ("elapsed", elapsed.clone()),
            ("percent", percent.to_string()),
            ("done", p.completed.to_string()),
            ("total", total.to_string()),
        ]);
        tooltip.push(' ');
        tooltip += &i18n_format(&m.tr("Repeat {repeat} of {repeats}."), &[
            ("repeat", p.repeat.to_string()),
            ("repeats", p.repeats.to_string()),
        ]);
        if p.outcome.is_none() {
            tooltip.push(' ');
            tooltip += &m.tr("Press F9 to stop playback.");
        }
        HudContent {
            dot: match p.outcome {
                None => Dot::Play,
                Some(Outcome::Completed) => Dot::Done,
                Some(Outcome::Cancelled) => Dot::Stopped,
                Some(Outcome::Failed) => Dot::Failed,
            },
            clock: elapsed,
            count: format!("{percent}%"),
            key: if p.outcome.is_none() { m.shortcut_name("picker") } else { String::new() },
            stats: vec![
                format!("↻ {}/{}", p.repeat, p.repeats),
                format!("# {}/{}", p.step, p.total),
                format!("Σ {}/{}", p.completed, total),
            ],
            detail: if p.name.is_empty() { action } else { format!("{action} · {}", p.name) },
            compact: false,
            width: 260,
            tooltip,
        }
    }

    fn update_playback_hud(&self) {
        if let Some(hud) = &self.playback_hud
            && hud.is_visible() {
                hud.update(self.playback_content());
            }
    }

    fn update_afk_hud(&mut self) {
        let covered = popup::is_visible() || self.playback_hud.as_ref().is_some_and(|h| h.is_visible());
        if !self.afk.active() || covered {
            if let Some(hud) = &self.afk_hud {
                hud.hide();
            }
            return;
        }
        let scope = Scope::from_setting(self.lock().settings.str("afk_scope"));
        let Some((game, mode)) = self.afk.view(scope) else { return };
        if self.afk_hud.is_none() {
            self.afk_hud = Hud::new("Anti-AFK", true);
            if let Some(hud) = &self.afk_hud {
                let events = self.events.clone();
                hud.on_click(move || {
                    let _ = events.send(Event::Ui(Command::AfkCompact));
                });
            }
        }
        let now = Instant::now();
        let running = self.afk.started().map(|s| now.saturating_duration_since(s).as_secs()).unwrap_or(0);
        let next = self.afk.next_in(now).as_secs();
        let content = {
            let m = self.lock();
            let detail = match mode {
                "paused" => m.tr("Paused · focus GFN"),
                "elsewhere" => m.tr("Paused · GFN is on another desktop"),
                _ => {
                    let source = match mode {
                        "background" => "Next input in {time} · background",
                        "desktop" => "Next input in {time} · other desktop",
                        _ => "Next input in {time}",
                    };
                    i18n_format(&m.tr(source), &[("time", elapsed_text(next))])
                }
            };
            let compact = m.settings.bool("afk_compact");
            let hint = m.tr(if compact { "Click to show details." } else { "Click to show only the icon." });
            let tooltip = format!(
                "{} {detail} {hint}",
                i18n_format(&m.tr("Anti-AFK has been on for {elapsed}. Turn it off from the F9 menu."), &[(
                    "elapsed",
                    elapsed_text(running)
                )])
            );
            HudContent {
                dot: Dot::Mouse,
                clock: elapsed_text(running),
                count: m.tr("Anti-AFK on"),
                key: String::new(),
                stats: Vec::new(),
                detail,
                compact,
                width: 220,
                tooltip,
            }
        };
        if let Some(hud) = &self.afk_hud {
            if hud.is_visible() {
                hud.update(content);
            } else {
                hud.show(content, (game.x, game.y, game.width, game.height));
            }
        }
    }

    // ----- periodic work -----

    fn tick(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.last_scan) >= SCAN_EVERY {
            trace("scan");
            self.scan();
            trace("afk hud");
            self.update_afk_hud_throttled();
            self.update_calibration_hud();
            trace("status");
            let visible = popup::is_visible();
            let every = if visible { Duration::from_secs(3) } else { Duration::from_secs(15) };
            if self.last_status.is_none_or(|at| at.elapsed() >= every) {
                self.poll_status();
            }
            trace("tray");
            self.update_tray();
            trace("tick done");
        }
        // No anti-AFK input while a calibration point is being chosen.
        let busy = (self.lock().busy && !self.utility_running) || self.calibrating;
        let was_active = self.afk.active();
        let scope = Scope::from_setting(self.lock().settings.str("afk_scope"));
        self.afk.tick(now, scope, busy);
        if was_active != self.afk.active() {
            self.lock().afk = Some(self.afk.active());
            self.update_tray();
            self.changed();
        }
        if self.afk.switching() {
            return;
        }
        if matches!(self.lock().recording, Some(Recording::Running { .. })) {
            self.update_record_hud();
        }
        // Playback HUD: keep the clock alive, then drop the result after a moment.
        let (running, finished_at) = {
            let m = self.lock();
            (m.playback.running, m.playback.finished_at)
        };
        if running {
            self.update_playback_hud();
        } else if finished_at.is_some_and(|at| at.elapsed() >= RESULT_HOLD) {
            if let Some(hud) = &self.playback_hud {
                hud.hide();
            }
            self.lock().playback.finished_at = None;
        }
    }

    fn update_afk_hud_throttled(&mut self) {
        if !self.afk.switching() {
            self.update_afk_hud();
        }
    }
}


/// "{name}" placeholders, as Python's str.format with keyword arguments.
pub fn i18n_format(template: &str, values: &[(&str, String)]) -> String {
    let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    gfn_core::i18n::format(template, &pairs)
}

/// What the playback HUD calls an action; never its value (typed text, accounts, passwords).
pub fn action_label(action: &str) -> &'static str {
    match action.split(':').next().unwrap_or("") {
        "" => "Starting playback",
        "wait" => "Waiting",
        "id" => "Enter saved account",
        "pw" => "Enter saved password",
        "key" => "Key press",
        "down" => "Key pressed",
        "up" => "Key released",
        "click" => "Mouse click",
        "move" => "Move pointer",
        "button" => "Mouse button",
        "wheel" => "Scroll",
        "text" => "Text entry",
        "clear" => "Clear field",
        "enter" => "Enter",
        "tab" => "Tab",
        "shifttab" => "Shift+Tab",
        _ => "Action",
    }
}

fn describe(event: &Event) -> String {
    match event {
        Event::Hotkey(e) => format!("hotkey {e:?}"),
        Event::Tray(e) => format!("tray {e:?}"),
        Event::Control(a) => format!("control {a}"),
        Event::Ui(c) => format!("ui {c:?}"),
        Event::Progress(_) => "progress".into(),
        Event::Finished { message, .. } => format!("finished {message}"),
        Event::VpnStatus(s) => format!("vpn {s:?}"),
        Event::RecordProgress { count, .. } => format!("record progress {count}"),
        Event::Recorded { steps, reason } => format!("recorded {} ({reason})", steps.len()),
    }
}

pub fn trace(step: &str) {
    if std::env::var_os("GFN_FLOW_TRACE").is_some() {
        eprintln!("trace: {step}");
    }
}
