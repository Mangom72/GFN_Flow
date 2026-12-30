//! The background controller: hotkeys, tray, control endpoint, detection, playback and tools.
//! It owns the logic of the Python app's Picker; the UI only draws the shared model and sends
//! commands back.
//!
//! Lock rule: never hold the model lock while calling into the popup window (show, hide,
//! focus); the UI thread locks the model on every frame.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use gfn_core::calibration;
use gfn_core::detection::{Game, Window, candidates, pattern_matches, session_key};
use gfn_core::image::RgbImage;
use gfn_core::library::{Library, Macro, atomic_write};
use gfn_core::profiles::{self, LegacyProfiles, Profile, detect_profile};
use gfn_core::recorder::{self, Hint};
use gfn_core::runner::{Cancel, Device, Progress, Runner};
use gfn_core::schedule;
use gfn_core::settings::{Chord, shortcut_chord};
use gfn_core::vision::{self, Detection};
use gfn_core::workflows::{self, Step, Workflow, WorkflowRunner};
use gfn_core::{Error, Result};
use gfn_windows::credentials::{CredentialStore, legacy_account};
use gfn_windows::gamepad::Gamepads;
use gfn_windows::hotkeys::{CALIBRATION_CHORD, HotkeyEvent, Hotkeys};
use gfn_windows::hud::{Dot, Hud, HudContent};
use gfn_windows::background::BackgroundDevice;
use gfn_windows::input::{WinDevice, cursor_position};
use gfn_windows::recording::InputDevices;
use gfn_windows::tray::{MenuItem, Tray, TrayEvent};
use gfn_windows::window::{active_window, all_windows, gfn_process_running};
use gfn_windows::paths;
use serde_json::json;

use crate::model::{CHOOSE_MESSAGE, CaptureOwner, DEFAULT_MESSAGE, Delivered, LoginChoice, Model, Outcome, Playback, RecordRequest, RecordResult, Recording, View};
use crate::popup;
use crate::tools::afk::{Afk, Scope};
use crate::tools::cloud;
use gfn_core::cloud::{Force, Outcome as CloudOutcome, Snapshot, Step as CloudStep};
use crate::tools::discord::{self, Discord};
use crate::tools::{elapsed_text, hotspot, restart, vpn, vpn_servers};

const SCAN_EVERY: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(100);
const RESULT_HOLD: Duration = Duration::from_secs(3);

/// How long a game stays on Discord after its window title is gone.
const DISCORD_GRACE: Duration = Duration::from_secs(10);

struct DiscordSession {
    title: String,
    name: String,
    start: u64,
    seen: Instant,
}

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
    /// Hide, then capture the pointer position on F9 in the matching game.
    CapturePoint(RecordRequest),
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
    /// p catalog, u use, a boot preferences.
    VpnProfiles(u8, Option<serde_json::Value>),
    /// Choose a .conf and import it for {provider, country}.
    VpnImport(serde_json::Value),
    VpnSearch,
    VpnSearchCancel,
    VpnLatency,
    VisualStart(String),
    VisualPause,
    VisualResume,
    VisualStop,
    /// Capture the workflow's game for a template; the image comes back tagged with `token`.
    VisualCapture { token: u64, pattern: String, width: i64, height: i64 },
    /// Look for `step`'s template in the workflow's game, without sending input.
    VisualTest { workflow: Box<Workflow>, step: Box<Step> },
    VisualImport(u64),
    /// Pick a macro export file: (exporting, the current path).
    ChooseFile(bool, String),
    CloudSignIn,
    CloudCancelSignIn,
    CloudSignOut,
    CloudSync,
    CloudPassphrase(Hidden),
    /// After a conflict: true uses the cloud copy, false keeps this PC's.
    CloudChoose(bool),
}

/// A secret in a command; never written to the trace.
#[derive(Clone)]
pub struct Hidden(pub String);

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<hidden>")
    }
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
    VpnProfiles { op: u8, result: std::result::Result<serde_json::Value, String> },
    VpnSearchProgress(serde_json::Value),
    VpnSearchFinished { report: Option<serde_json::Value>, error: String },
    VpnMessage(String),
    VpnLatency { generation: u64, latency: Option<f64> },
    DialogClosed,
    VisualProgress { state: String, step: usize, message: String },
    VisualFinished,
    VisualImage { token: u64, result: std::result::Result<RgbImage, String> },
    /// The most similar place, and the similarity the step needs.
    VisualTested(std::result::Result<(Option<Detection>, f64), String>),
    VisualImported { token: u64, result: std::result::Result<RgbImage, String> },
    FileChosen { exporting: bool, path: String },
    DiscordList(std::result::Result<gfn_core::discord::Catalog, String>),
    /// Discord's list with GFN's Korean titles.
    DiscordTitles(std::result::Result<gfn_core::discord::Catalog, String>),
    DiscordStatus(discord::Status),
    CloudSignedIn(std::result::Result<String, String>),
    CloudSynced { result: std::result::Result<Option<CloudStep>, String>, force: Force },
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
    vpn_cancel: Arc<AtomicBool>,
    /// Playback or recording is sending or capturing input (stops a server test).
    input_active: Arc<AtomicBool>,
    vpn_watching: Arc<AtomicBool>,
    last_vpn_game: Option<(String, String)>,
    cancel: Option<Arc<Cancel>>,
    focus_hidden_at: Option<Instant>,
    last_scan: Instant,
    last_status: Option<Instant>,
    status_polling: bool,
    utility_running: bool,
    /// The day each scheduled macro last played, and the minute last checked.
    schedule_runs: schedule::Runs,
    schedule_minute: Option<u32>,
    profiles_stamp: Option<SystemTime>,
    visual_cancel: Option<Arc<Cancel>>,
    visual_game: Option<Game>,
    /// Game sessions that already ran a workflow (workflow-sessions.json): an automatic
    /// workflow starts once per session.
    claims: BTreeSet<String>,
    discord: Option<Discord>,
    /// The game Discord shows: its window title, the shown name, since when, and when it was last seen.
    discord_session: Option<DiscordSession>,
    discord_loading: bool,
    discord_list_after: Instant,
    discord_titles_after: Instant,
    cloud_cancel: Arc<AtomicBool>,
    /// When to look for changes again, and when the cloud copy was last checked.
    cloud_next: Instant,
    cloud_checked: Option<Instant>,
    /// A cloud copy to use here once nothing runs and the popup is closed.
    cloud_pending: Option<CloudStep>,
    /// The cloud copy of a conflict, kept in the backup folder if this PC's copy replaces it.
    cloud_conflict: Option<Snapshot>,
    gamepads: Gamepads,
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

fn claims_path() -> PathBuf {
    paths::config_dir().join("workflow-sessions.json")
}

fn load_claims() -> BTreeSet<String> {
    std::fs::read_to_string(claims_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .map(|claims| claims.into_iter().collect())
        .unwrap_or_default()
}

pub fn load_attempted() -> Vec<String> {
    std::fs::read_to_string(state_file("sessions.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Threads that are sending a macro's input.
static SENDING: AtomicUsize = AtomicUsize::new(0);

/// Counts one such thread for as long as it lives.
struct Sending;

impl Sending {
    fn start() -> Self {
        SENDING.fetch_add(1, Ordering::SeqCst);
        Sending
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        SENDING.fetch_sub(1, Ordering::SeqCst);
    }
}

fn wait_for_input(limit: Duration) {
    let deadline = Instant::now() + limit;
    while SENDING.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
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
            vpn_cancel: Arc::new(AtomicBool::new(false)),
            input_active: Arc::new(AtomicBool::new(false)),
            vpn_watching: Arc::new(AtomicBool::new(false)),
            last_vpn_game: None,
            cancel: None,
            focus_hidden_at: None,
            last_scan: Instant::now() - SCAN_EVERY,
            last_status: None,
            status_polling: false,
            utility_running: false,
            schedule_runs: schedule::Runs::open(paths::state_dir().join("schedule.json")),
            schedule_minute: None,
            profiles_stamp: profiles_stamp(),
            visual_cancel: None,
            visual_game: None,
            claims: load_claims(),
            discord: None,
            discord_session: None,
            discord_loading: false,
            discord_list_after: Instant::now(),
            discord_titles_after: Instant::now(),
            cloud_cancel: Arc::new(AtomicBool::new(false)),
            cloud_next: Instant::now() + Duration::from_secs(10),
            cloud_checked: None,
            cloud_pending: None,
            cloud_conflict: None,
            gamepads: Gamepads::new(),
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
        // The Google sign-in of an earlier start: without it, cloud save would look signed out.
        self.cloud_refresh();
        cloud::forget_own_client();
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
        for cancel in [&self.cancel, &self.visual_cancel].into_iter().flatten() {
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
        // A cancelled macro still has to let go of the keys and buttons it holds.
        wait_for_input(Duration::from_secs(3));
        self.vpn_cancel.store(true, Ordering::SeqCst);
        vpn::wait_for_scan(Duration::from_secs(30));
        let _ = std::fs::remove_file(paths::runtime_dir().join("picker-endpoint.json"));
        std::process::exit(0);
    }

    fn tooltip(&self) -> String {
        let (key, dev) = { let m = self.lock(); (m.shortcut_name("picker"), m.dev) };
        let name = if dev { "GFN Flow (dev)" } else { "GFN Flow" };
        if key.is_empty() { name.into() } else { format!("{name} · {key}") }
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
            Event::Hotkey(HotkeyEvent::CapturedInput(input)) => {
                let mut m = self.lock();
                if m.capture == Some(CaptureOwner::Remap) {
                    m.captured_input = Some(input);
                    drop(m);
                    self.changed();
                }
            }
            Event::Hotkey(HotkeyEvent::OpenWindow) => {
                let free = {
                    let m = self.lock();
                    !m.busy && m.recording.is_none() && m.login_choice.is_none()
                };
                if free && !popup::is_visible() {
                    self.show_popup();
                }
            }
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
                    } else if let Some(text) = other.strip_prefix("text:").filter(|_| cfg!(debug_assertions)) {
                        self.lock().test_keys.push(format!("t:{text}"));
                        self.changed();
                    } else if let Some(key) = other.strip_prefix("key:").filter(|_| cfg!(debug_assertions)) {
                        self.lock().test_keys.push(format!("k:{key}"));
                        self.changed();
                    } else if let Some(values) = other.strip_prefix("wheel:") {
                        let numbers: Vec<f32> = values.split(',').filter_map(|v| v.parse().ok()).collect();
                        if let [x, y, dy] = numbers[..] {
                            self.lock().test_wheels.push((x, y, dy));
                            self.changed();
                        }
                    } else if other == "cloud-preview" && cfg!(debug_assertions) {
                        // Screen checks: the signed-in view with every notice, and no sync.
                        self.cloud_next = Instant::now() + Duration::from_secs(3600);
                        let mut m = self.lock();
                        m.cloud.email = "player@example.com".into();
                        m.cloud.synced_at = Some(1_766_000_000.0);
                        m.cloud.conflict = true;
                        m.cloud.locked = Some(false);
                        drop(m);
                        self.changed();
                    } else if let Some(values) = other.strip_prefix("drag:").filter(|_| cfg!(debug_assertions)) {
                        let numbers: Vec<f32> = values.split(',').filter_map(|v| v.parse().ok()).collect();
                        if let Ok(points) = numbers.try_into() {
                            self.lock().test_drags.push(points);
                            self.changed();
                        }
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
            Event::VpnProfiles { op, result } => self.vpn_profiles_done(op, result),
            Event::VpnSearchProgress(values) => {
                let state = json!({
                    "stage": values[0], "index": values[1], "total": values[2], "server": values[3], "rows": values[4],
                });
                self.lock().vpn_panel.test = state;
                self.changed();
            }
            Event::VpnSearchFinished { report, error } => {
                {
                    let mut m = self.lock();
                    m.vpn_panel.testing = false;
                    m.vpn_panel.test = if error.is_empty() { json!({}) } else { json!({"error": error}) };
                    if let Some(report) = report {
                        m.vpn_panel.report = report;
                    }
                }
                self.poll_status();
                self.changed();
            }
            Event::VpnMessage(message) => {
                self.lock().message = message;
                self.poll_status();
                self.changed();
            }
            Event::VpnLatency { generation, latency } => {
                let mut m = self.lock();
                if m.vpn_panel.latency_generation == generation {
                    m.vpn_panel.latency = Some(latency);
                    drop(m);
                    self.changed();
                }
            }
            Event::DialogClosed => {
                self.lock().vpn_panel.dialog = false;
                if popup::is_visible() {
                    popup::focus();
                }
            }
            Event::VisualProgress { state, step, message } => {
                let mut m = self.lock();
                if m.visual.active && !m.visual.paused {
                    m.visual.state = state;
                    m.visual.step = step;
                    m.visual.message = message.clone();
                    m.message = message;
                }
                drop(m);
                self.changed();
            }
            Event::VisualFinished => self.visual_finished(),
            Event::VisualImage { token, result } => {
                let notice = match result {
                    Ok(image) => {
                        self.lock().visual.delivered = Some((token, Delivered::Image(image)));
                        ("Captured. Drag over the part to wait for, then select Use this part.".to_string(), false)
                    }
                    Err(error) => (error, true),
                };
                self.image_done(notice, true);
            }
            Event::VisualTested(result) => {
                let notice = match result {
                    Ok((None, _)) => ("Not found: the image is larger than the searched part of the screen.".to_string(), true),
                    Ok((Some(found), needed)) => {
                        let ok = found.score >= needed;
                        let template = self.lock().tr(if ok {
                            "Found it: {score}% similar. No input was sent."
                        } else {
                            "Not found. The closest place is {score}% similar; {needed}% is needed. Check that the image is on screen and has no moving background in it."
                        });
                        let score = (found.score * 1000.0).floor() / 10.0;
                        let needed = (needed * 1000.0).round() / 10.0;
                        (i18n_format(&template, &[("score", score.to_string()), ("needed", needed.to_string())]), !ok)
                    }
                    Err(error) => (error, true),
                };
                self.image_done(notice, true);
            }
            Event::FileChosen { exporting, path } => {
                self.lock().chosen_file = Some((exporting, path));
                self.changed();
            }
            Event::VisualImported { token, result } => {
                let notice = {
                    let mut m = self.lock();
                    let saved = result.and_then(|image| {
                        let store = m.visual.store.as_ref().ok_or_else(|| "Visual workflows are unavailable.".to_string())?;
                        store.save_image(&image).map_err(|e| e.to_string())
                    });
                    match saved {
                        Ok(name) => {
                            m.visual.delivered = Some((token, Delivered::Imported(name)));
                            None
                        }
                        Err(error) if error.is_empty() => None, // The dialog was cancelled.
                        Err(error) => Some((error, true)),
                    }
                };
                self.lock().visual.busy = false;
                if let Some(notice) = notice {
                    self.lock().visual.notice = Some(notice);
                }
                self.changed();
            }
            Event::DiscordList(result) => {
                self.discord_loading = false;
                match result {
                    Ok(catalog) => self.lock().discord.catalog = Some(Arc::new(catalog)),
                    Err(error) => {
                        eprintln!("{error}");
                        self.discord_list_after = Instant::now() + Duration::from_secs(120);
                        self.discord_shows("", "Discord's game list could not be downloaded.");
                    }
                }
            }
            Event::DiscordTitles(result) => {
                self.discord_loading = false;
                // A title GFN's list does not have is looked up again later.
                let wait = match result {
                    Ok(catalog) => {
                        self.lock().discord.catalog = Some(Arc::new(catalog));
                        3600
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        120
                    }
                };
                self.discord_titles_after = Instant::now() + Duration::from_secs(wait);
                self.update_discord();
            }
            Event::DiscordStatus(status) => match status {
                discord::Status::Shown(name) => self.discord_shows(&name, ""),
                discord::Status::NotRunning => self.discord_shows("", "Discord is not running."),
                discord::Status::Refused => self.discord_shows("", "Discord did not accept this ID."),
                discord::Status::Cleared => {}
            },
            Event::CloudSignedIn(result) => self.cloud_signed_in(result),
            Event::CloudSynced { result, force } => self.cloud_synced(result, force),
            Event::VpnStatus(status) => {
                self.status_polling = false;
                let mut m = self.lock();
                if !m.busy || !self.utility_running {
                    m.vpn = status;
                }
                m.vpn_panel.missing = status.is_none() && !vpn::installed();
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
                let capturing = {
                    let m = self.lock();
                    m.capture.is_some() || m.vpn_panel.dialog
                };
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
                self.cancel_recording();
                let mut m = self.lock();
                m.pending = None;
                m.point_capture = None;
                m.message = "Queued action cancelled.".into();
                drop(m);
                self.changed();
            }
            Command::CapturePoint(request) => {
                {
                    let mut m = self.lock();
                    m.pending = None;
                    m.point_capture = Some(request);
                    m.message = "Move your pointer to the desired position in the matching game and press F9. No click will be sent.".into();
                }
                self.hide();
                self.changed();
            }
            Command::Queue(id) => {
                let mut m = self.lock();
                m.point_capture = None;
                m.pending = Some(id);
                m.message = "Queued. Focus the matching game and press F9 to run it.".into();
                drop(m);
                self.changed();
            }
            Command::Capture(owner) => {
                let mut m = self.lock();
                m.capture = owner.clone();
                m.captured = None;
                m.captured_input = None;
                drop(m);
                if let Some(hotkeys) = &self.hotkeys {
                    hotkeys.set_capturing(owner.is_some(), owner == Some(CaptureOwner::Remap));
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
                self.refresh_chords(); // The input replacements are a setting.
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
            Command::CloudSignIn => self.cloud_sign_in(),
            Command::CloudCancelSignIn => self.cloud_cancel.store(true, Ordering::SeqCst),
            Command::CloudSignOut => self.cloud_sign_out(),
            Command::CloudSync => self.cloud_start(Force::None, true),
            Command::CloudPassphrase(passphrase) => self.cloud_passphrase(passphrase.0),
            Command::CloudChoose(use_cloud) => self.cloud_choose(use_cloud),
            Command::ArmRecording(request) => self.arm_recording(request),
            Command::CancelRecording => self.cancel_recording(),
            Command::AcknowledgeRecording => self.lock().record_review = false,
            Command::Calibrate => self.calibrate_action(),
            Command::VpnProfiles(op, payload) => self.vpn_profiles(op, payload),
            Command::VpnImport(selection) => self.vpn_import(selection),
            Command::VpnSearch => self.vpn_search(),
            Command::VpnSearchCancel => self.vpn_cancel.store(true, Ordering::SeqCst),
            Command::VisualStart(id) => {
                let game = {
                    let m = self.lock();
                    let pattern = m.visual.store.as_ref().and_then(|s| s.get(&id)).map(|w| w.game.clone()).unwrap_or_default();
                    if Self::visual_blocked(&m) {
                        Err("Could not start. Finish the running macro, recording or test first.".into())
                    } else {
                        Self::visual_game_for(&m, &pattern)
                    }
                };
                match game {
                    Ok(game) => {
                        self.visual_start(&id, Some(game), false);
                    }
                    Err(error) => self.visual_notice(&error, true),
                }
            }
            Command::VisualPause => self.visual_pause(),
            Command::VisualResume => self.visual_resume(),
            Command::VisualStop => self.visual_stop(),
            Command::VisualCapture { token, pattern, width, height } => self.visual_image(token, pattern, Some((width, height)), None),
            Command::VisualTest { workflow, step } => {
                let pattern = workflow.game.clone();
                self.visual_image(0, pattern, None, Some((*workflow, *step)));
            }
            Command::VisualImport(token) => self.visual_import(token),
            Command::ChooseFile(exporting, initial) => self.choose_file(exporting, initial),
            Command::VpnLatency => {
                let generation = {
                    let mut m = self.lock();
                    m.vpn_panel.latency_generation += 1;
                    m.vpn_panel.latency = None;
                    m.vpn_panel.latency_generation
                };
                let events = self.events.clone();
                std::thread::spawn(move || {
                    let latency = vpn_servers::current_latency(&|| false);
                    let _ = events.send(Event::VpnLatency { generation, latency });
                });
            }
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

    /// The popup size of a page: the library height for Macro Studio, and for Settings opened
    /// from it; the picker height otherwise (SIZES).
    fn size_for(&self, view: View) -> (i32, i32) {
        let m = self.lock();
        let (width, picker, library) = m.settings.size();
        match view {
            View::Picker => (width, picker),
            View::Studio => (width, library),
            View::Settings if m.settings_return == View::Studio => (width, library),
            View::Settings => (width, picker),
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
                    hotkeys.set_capturing(false, false);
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
        m.settings_return = View::Picker;
        m.requested_view = Some(View::Picker);
        m.reset_seq += 1;
    }

    fn show_view(&mut self, view: View) {
        if self.lock().busy && view != View::Picker {
            return;
        }
        if view == View::Studio {
            self.visual_pause();
        }
        if !popup::is_visible() {
            self.open(false);
            if !self.lock().visible {
                return;
            }
        }
        {
            let mut m = self.lock();
            if view == View::Settings && m.view != View::Settings {
                m.settings_return = m.view;
            }
            m.view = view;
            m.requested_view = Some(view);
        }
        let (width, height) = self.size_for(view);
        popup::resize(width, height);
        popup::focus();
        if view == View::Settings {
            self.vpn_profiles(b'p', None);
        }
        self.changed();
    }

    fn toggle(&mut self) {
        let busy = self.lock().busy && !self.utility_running;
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
        if self.lock().vpn_panel.testing {
            self.show_view(View::Settings);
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
        if self.utility_running {
            // The VPN, hotspot or a restart is at work: the popup shows it, but starts nothing.
            if popup::is_visible() {
                if auto {
                    self.hide();
                }
            } else {
                let active = active_window();
                let allowed = !auto || Self::can_open_on_f9(&self.lock(), &active);
                if allowed {
                    self.show_popup();
                }
            }
            return;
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
        if !was_visible {
            // F9 in the game opens the panel and pauses; resuming is explicit.
            self.visual_pause();
        }
        let visual_active = self.visual_cancel.is_some();
        let visual_key = self.visual_game.as_ref().map(|g| session_key(&g.0, g.1.as_ref()));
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
                if let (Some(Recording::Armed(request)), false) = (m.recording.clone(), visual_active) {
                    if auto && focused_game && request.matches(&active) {
                        Next::Record(request)
                    } else {
                        if auto {
                            m.record_notice = Some("Focus the matching game and press F9 to start recording.".into());
                        }
                        Next::Studio
                    }
                } else if let (true, Some(request), false) = (auto, m.point_capture.clone(), visual_active) {
                    let point = request
                        .matches(&active)
                        .then(|| cursor_position().ok().and_then(|c| recorder::reference_point(&active, request.width, request.height, c)))
                        .flatten();
                    match point {
                        Some(point) => {
                            m.point_capture = None;
                            m.captured_point = Some(point);
                            Next::Studio
                        }
                        None => {
                            m.message = "Focus the matching game with the pointer at your target, then press F9 to capture.".into();
                            Next::Show
                        }
                    }
                } else if auto && m.pending.is_some() && !visual_active {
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
                    if auto && first_login && focused_game && !visual_active {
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
                                CHOOSE_MESSAGE.into()
                            } else if m.library.auto_for(&game.0.title).is_none() {
                                CHOOSE_MESSAGE.into()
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
                        if visual_key.is_some() && visual_key == m.game.as_ref().map(|g| session_key(&g.0, g.1.as_ref())) {
                            m.message = "Visual workflow paused. Open Visual Workflows in Macro Studio to resume or stop.".into();
                        }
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
        self.visual_pause();
        {
            let mut m = self.lock();
            m.view = View::Studio;
            m.requested_view = Some(View::Studio);
        }
        self.show_popup();
        popup::focus();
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
            if m.visual.active {
                m.record_notice = Some("Stop the visual workflow before recording.".into());
                drop(m);
                self.changed();
                return;
            }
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
                    width: 0,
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
                    width: 0,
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

    // ----- VPN profiles and server test -----

    fn vpn_profiles(&mut self, op: u8, payload: Option<serde_json::Value>) {
        {
            let mut m = self.lock();
            if m.vpn_panel.pending {
                return;
            }
            m.vpn_panel.pending = true;
            m.vpn_panel.error.clear();
        }
        self.changed();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let result = vpn::profiles(op, payload.as_ref()).map_err(|error| {
                if op == b'p' { "VPN profile service unavailable.".to_string() } else { error.to_string() }
            });
            let _ = events.send(Event::VpnProfiles { op, result });
        });
    }

    fn vpn_profiles_done(&mut self, op: u8, result: std::result::Result<serde_json::Value, String>) {
        {
            let mut m = self.lock();
            let panel = &mut m.vpn_panel;
            panel.pending = false;
            match result {
                Ok(catalog) => {
                    panel.error.clear();
                    panel.catalog = Some(catalog);
                    if matches!(op, b'i' | b'u') && !panel.testing {
                        panel.test = json!({});
                    }
                }
                Err(error) => {
                    panel.error = error;
                    if op == b'p' {
                        panel.catalog = None;
                    }
                }
            }
        }
        self.poll_status();
        self.changed();
    }

    /// Ask for a WireGuard file, then import it for the chosen provider and country.
    fn vpn_import(&mut self, selection: serde_json::Value) {
        {
            let mut m = self.lock();
            if m.vpn_panel.pending || m.vpn_panel.dialog {
                return;
            }
            m.vpn_panel.dialog = true;
        }
        let owner = popup::handle().map(|h| h as isize).unwrap_or(0);
        let events = self.events.clone();
        let title = self.lock().tr("Import .conf");
        std::thread::spawn(move || {
            let chosen = crate::tools::dialog::open_conf(owner, &title);
            let _ = events.send(Event::DialogClosed);
            let Some(path) = chosen else { return };
            let content = (|| -> std::result::Result<String, String> {
                let unreadable = || "Could not read the WireGuard file.".to_string();
                let path = std::path::Path::new(&path);
                if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("conf")) || !path.is_file() {
                    return Err(unreadable());
                }
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(path).map_err(|_| unreadable())?, (vpn::FILE_LIMIT + 1) as u64), &mut bytes)
                    .map_err(|_| unreadable())?;
                if bytes.len() > vpn::FILE_LIMIT {
                    return Err("The WireGuard file is too large.".into());
                }
                let text = String::from_utf8(bytes).map_err(|_| unreadable())?;
                Ok(text.strip_prefix('\u{feff}').map(String::from).unwrap_or(text))
            })();
            let result = content.and_then(|config| {
                let mut payload = selection;
                payload["config"] = json!(config);
                vpn::profiles(b'i', Some(&payload)).map_err(|e| e.to_string())
            });
            let _ = events.send(Event::VpnProfiles { op: b'i', result });
        });
    }

    fn vpn_search(&mut self) {
        let refusal = {
            let m = self.lock();
            if m.vpn_panel.testing || m.busy || m.visual.active {
                return;
            }
            if m.vpn.is_none() {
                Some("Import a WireGuard profile in VPN settings first.")
            } else if m.recording.is_some() || m.pending.is_some() {
                Some("Finish the pending macro action before testing VPN servers.")
            } else {
                None
            }
        };
        if let Some(error) = refusal {
            self.lock().vpn_panel.test = json!({"error": error});
            self.changed();
            return;
        }
        self.vpn_cancel = Arc::new(AtomicBool::new(false));
        {
            let mut m = self.lock();
            m.vpn_panel.testing = true;
            m.vpn_panel.test = json!({"stage": "fetch"});
        }
        self.changed();
        let (events, cancel, input) = (self.events.clone(), self.vpn_cancel.clone(), self.input_active.clone());
        std::thread::spawn(move || {
            let progress_events = events.clone();
            let result = vpn::scan(
                |values| {
                    let _ = progress_events.send(Event::VpnSearchProgress(values.clone()));
                },
                move || cancel.load(Ordering::SeqCst) || input.load(Ordering::SeqCst),
            );
            let (report, error) = match result {
                Ok(vpn::Scan::Report(report)) => (Some(report), String::new()),
                Ok(vpn::Scan::Cancelled) => (None, "Server test cancelled. Previous server kept.".to_string()),
                Err(error) => (None, error.to_string()),
            };
            let _ = events.send(Event::VpnSearchFinished { report, error });
        });
    }

    /// When a game starts and the last test says going direct is faster on this network,
    /// disconnect the VPN after 10 seconds unless the game or the VPN changes.
    fn watch_vpn(&mut self) {
        let window = active_window();
        if window.is_gfn_idle() {
            self.last_vpn_game = None;
        }
        let key = (window.address.clone(), window.title.clone());
        if !window.is_gfn_session() || self.last_vpn_game.as_ref() == Some(&key) || self.vpn_watching.load(Ordering::SeqCst) {
            return;
        }
        self.last_vpn_game = Some(key);
        self.vpn_watching.store(true, Ordering::SeqCst);
        let (events, watching, input) = (self.events.clone(), self.vpn_watching.clone(), self.input_active.clone());
        let manual = self.lock().vpn_panel.report.clone();
        std::thread::spawn(move || {
            let post = |message: &str| {
                let _ = events.send(Event::VpnMessage(message.into()));
            };
            let latest = || vpn::profiles(b'p', None).map(|catalog| vpn_servers::latest_profile_report(&catalog, &manual));
            let same_window = || {
                let current = active_window();
                current.address == window.address && current.title == window.title
            };
            let result = (|| -> Result<bool> {
                if vpn::status() != Some(true) {
                    return Ok(false);
                }
                let report = latest()?;
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                let age = now - report["tested_at"].as_f64().unwrap_or(0.0);
                if !vpn_servers::direct_connection_is_fastest(&report) || !(0.0..=86400.0).contains(&age) || !vpn_servers::same_network(&report) {
                    return Ok(false);
                }
                post("Without VPN is faster · disconnecting in 10s");
                let deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(500));
                    if !same_window() || vpn::status() != Some(true) {
                        return Ok(false);
                    }
                }
                if !same_window()
                    || !vpn_servers::same_network(&report)
                    || vpn::status() != Some(true)
                    || input.load(Ordering::SeqCst)
                    || latest()?["tested_at"] != report["tested_at"]
                {
                    return Ok(false);
                }
                vpn::set_connected(false)?;
                Ok(true)
            })();
            match result {
                Ok(true) => post("Disconnected · without VPN was faster"),
                Ok(false) => {}
                Err(_) => post("Automatic VPN disconnect cancelled."),
            }
            watching.store(false, Ordering::SeqCst);
        });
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

    /// Background input: the game's own window, whether or not it is in front.
    fn verify_background(profiles: &[Profile], game: Option<&Game>) -> Result<Window> {
        let Some(game) = game else { return Err(Error::msg("No game selected.")) };
        let Some(hwnd) = gfn_windows::window::hwnd_of(&game.0.address) else {
            return Err(Error::msg("The GFN window closed, so input stopped."));
        };
        let window = gfn_windows::window::as_window(hwnd);
        let detected = detect_profile(profiles, &window.title);
        if session_key(&window, detected) != session_key(&game.0, game.1.as_ref()) {
            return Err(Error::msg("The game in the GFN window changed. No input was sent."));
        }
        if !gfn_core::detection::gfn_app_class(&window.window_class) {
            return Err(Error::msg("Selected window is no longer a GFN game."));
        }
        if gfn_windows::window::is_minimized(hwnd) {
            return Err(Error::msg("The GFN window is minimized, so input stopped. Keep it open while a macro runs."));
        }
        Ok(window)
    }

    /// Plays a normal macro whose daily time has come, once its game is open, the popup closed
    /// and the mouse and keyboard idle for a few seconds; checked once a minute (schedule.rs).
    fn run_schedules(&mut self) {
        let (year, month, day, now) = gfn_windows::window::local_time();
        if self.schedule_minute == Some(now) {
            return;
        }
        let today = schedule::day_key(year, month, day);
        let (due, games, ids) = {
            let m = self.lock();
            if m.busy || m.visual.active || m.login_choice.is_some() || popup::is_visible() {
                return;
            }
            // Nor between arming a recording (or choosing a macro or a position) and the F9
            // in the game that starts it.
            if m.recording.is_some() || m.record_review || m.pending.is_some() || m.point_capture.is_some() || self.calibrating {
                return;
            }
            let due: Vec<Macro> = m
                .library
                .macros()
                .iter()
                .filter(|x| x.enabled && !x.hidden && x.kind == "normal")
                .filter(|x| {
                    schedule::parse(&x.schedule).ok().flatten().is_some_and(|at| schedule::due(at, now, self.schedule_runs.last(&x.id), today))
                })
                .cloned()
                .collect();
            let ids: Vec<String> = m.library.macros().iter().map(|x| x.id.clone()).collect();
            (due, m.sessions.games.values().cloned().collect::<Vec<Game>>(), ids)
        };
        if due.is_empty() {
            self.schedule_minute = Some(now);
            return;
        }
        // Not while someone is typing or moving the mouse; checked again on the next scan.
        // Background input leaves the mouse and focus alone, so it need not wait.
        let background = self.lock().settings.bool("background_input");
        if !background && gfn_windows::window::input_idle_ms() < 5000 {
            return;
        }
        self.schedule_minute = Some(now);
        for mac in due {
            let Some(game) = games.iter().find(|g| g.0.is_gfn_session() && pattern_matches(&mac.title_re, &g.0.title)).cloned() else {
                continue;
            };
            let Some(hwnd) = gfn_windows::window::hwnd_of(&game.0.address) else { continue };
            if gfn_windows::window::is_minimized(hwnd) {
                gfn_windows::window::restore(hwnd);
            }
            if !background {
                if !gfn_windows::window::bring_to_front(hwnd) {
                    continue;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            let existing: Vec<&str> = ids.iter().map(String::as_str).collect();
            if let Err(error) = self.schedule_runs.mark(&mac.id, today, &existing) {
                eprintln!("Scheduled runs not saved: {error}");
            }
            eprintln!("Scheduled run: {}", mac.name);
            self.lock().game = Some(game);
            self.run_macro(&mac.id, false, None);
            break; // One at a time; the next due macro waits for the next minute.
        }
    }

    fn run_shortcut_macro(&mut self, ids: &[String], address: &str) {
        {
            let m = self.lock();
            if m.busy || m.login_choice.is_some() || m.visual.active {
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
            if m.busy || mac.hidden || !mac.enabled || self.visual_cancel.is_some() {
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
            let reopen = mac.opens_window(m.settings.bool("reopen_after_macro"));
            let type_delay = m.legacy.setting("TypeDelay", 20);
            let step_delay = m.legacy.setting("StepDelay", 15);
            let background = m.settings.bool("background_input");
            (mac, game, m.profiles.clone(), profile, reopen, type_delay, step_delay, background)
        };
        let (mac, game, profiles, profile, reopen, type_delay, step_delay, background) = prepared;
        let target = if background { game.as_ref().and_then(|g| gfn_windows::window::hwnd_of(&g.0.address)) } else { None };
        let target = target.map(|hwnd| hwnd as usize);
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
        let sending = Sending::start();
        let spawned = std::thread::Builder::new().name("gfn-playback".into()).spawn(move || {
            let _sending = sending;
            let device: Box<dyn Device> = match target {
                Some(hwnd) => Box::new(BackgroundDevice::new(hwnd as _)),
                None => Box::new(WinDevice),
            };
            let verify = || {
                if target.is_some() {
                    Self::verify_background(&profiles, game.as_ref())
                } else {
                    Self::verify_target(&profiles, game.as_ref())
                }
            };
            let progress_events = events.clone();
            let mut runner = Runner::new(
                &*device,
                verify,
                move |progress| {
                    let _ = progress_events.send(Event::Progress(progress));
                },
                cancel,
            );
            let result = (|| {
                let active = verify()?;
                if !pattern_matches(&mac.title_re, &active.title) {
                    return Err(Error::msg("This macro does not match the focused game."));
                }
                let profile = profile?;
                runner.run(&mac, &profile, &CredentialStore, type_delay, step_delay, full)
            })();
            let (message, outcome, reopen) = match result {
                Ok(()) => (format!("{} completed. F9 now opens the list.", mac.name), Outcome::Completed, reopen),
                // A failure always opens the window, to show its reason.
                Err(Error::Cancelled) => (format!("Action stopped: {}", Error::Cancelled), Outcome::Cancelled, mac.after_run != "hide"),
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

    // ----- visual workflows -----

    fn save_claims(&self) {
        let _ = atomic_write(&claims_path(), &json!(self.claims));
    }

    /// The pattern workflows use for a detected game: its profile's, or its saved game's.
    fn visual_pattern(m: &Model, game: &Game) -> Option<String> {
        if let Some(profile) = &game.1 {
            return Some(profile.title_re.clone());
        }
        let pattern = Library::game_pattern(&game.0.title);
        m.library.game_options(&m.profiles).iter().any(|(_, p)| *p == pattern).then_some(pattern)
    }

    fn visual_blocked(m: &Model) -> bool {
        m.busy || m.recording.is_some() || m.pending.is_some() || m.record_review || m.vpn_panel.testing || m.capture.is_some()
    }

    fn visual_notice(&self, text: &str, error: bool) {
        self.lock().visual.notice = Some((text.to_string(), error));
        self.changed();
    }

    /// Wait briefly for focus to return to the game after the popup hides, then check it.
    fn verify_after_hide(profiles: &[Profile], game: &Game) -> Result<Window> {
        let deadline = Instant::now() + Duration::from_millis(400);
        loop {
            match Self::verify_target(profiles, Some(game)) {
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                result => return result,
            }
        }
    }

    fn visual_start(&mut self, id: &str, game: Option<Game>, automatic: bool) -> bool {
        let prepared = {
            let guard = self.lock();
            let m = &*guard;
            if !m.visual.error.is_empty() || self.visual_cancel.is_some() || Self::visual_blocked(m) {
                return false;
            }
            let Some(workflow) = m.visual.store.as_ref().and_then(|s| s.get(id)).cloned() else { return false };
            let active = active_window();
            let game = game.filter(|_| !automatic).or_else(|| m.sessions.games.get(&active.address).cloned());
            let Some(game) = game else { return false };
            if automatic && active.address != game.0.address {
                return false;
            }
            let key = session_key(&game.0, game.1.as_ref());
            let live = m.sessions.games.get(&game.0.address).map(|g| session_key(&g.0, g.1.as_ref()));
            if live.as_ref() != Some(&key) || Self::visual_pattern(m, &game).as_deref() != Some(workflow.game.as_str()) {
                return false;
            }
            if automatic && self.claims.contains(&key) {
                return false;
            }
            (workflow, game, key, m.profiles.clone(), m.legacy.setting("TypeDelay", 20), m.legacy.setting("StepDelay", 15))
        };
        let (workflow, game, key, profiles, type_delay, step_delay) = prepared;
        // A manual start releases the popup; an automatic one never takes focus.
        if !automatic {
            self.hide();
        }
        if let Err(error) = Self::verify_after_hide(&profiles, &game) {
            let text = error.to_string();
            {
                let mut m = self.lock();
                m.visual.state = "failed".into();
                m.visual.message = text.clone();
                m.message = text.clone();
            }
            self.visual_notice(&text, true);
            return false;
        }
        self.claims.insert(key);
        self.save_claims();
        {
            let mut m = self.lock();
            if m.sessions.claim_first(Some(&game)) {
                Self::persist(&m);
            }
            let message = "Visual workflow running. Press F9 to pause it.";
            m.visual.active = true;
            m.visual.paused = false;
            m.visual.state = "running".into();
            m.visual.step = 0;
            m.visual.message = message.into();
            m.message = message.into();
        }
        let cancel = Cancel::new();
        self.visual_cancel = Some(cancel.clone());
        self.visual_game = Some(game.clone());
        self.set_macro_blocked(true);
        let host = VisualHost { model: self.model.clone(), events: self.events.clone(), profiles, game, cancel: cancel.clone(), type_delay, step_delay };
        let events = self.events.clone();
        let sending = Sending::start();
        let spawned = std::thread::Builder::new().name("gfn-workflow".into()).spawn(move || {
            let _sending = sending;
            // The runner reports the outcome through progress.
            let _ = WorkflowRunner::new(&host, cancel).run(&workflow);
            let _ = events.send(Event::VisualFinished);
        });
        if let Err(error) = spawned {
            self.visual_finished();
            let text = format!("Visual workflow could not start: {error}");
            let mut m = self.lock();
            m.visual.state = "failed".into();
            m.visual.message = text;
            return false;
        }
        self.update_tray();
        self.changed();
        true
    }

    fn visual_finished(&mut self) {
        self.visual_cancel = None;
        self.visual_game = None;
        self.set_macro_blocked(false);
        {
            let mut m = self.lock();
            m.visual.active = false;
            m.visual.paused = false;
        }
        self.update_tray();
        self.changed();
    }

    fn visual_pause(&mut self) {
        let Some(cancel) = &self.visual_cancel else { return };
        cancel.set_paused(true);
        let mut m = self.lock();
        if !m.visual.paused {
            m.visual.paused = true;
            m.visual.state = "paused".into();
            m.visual.message = "Paused. Resume returns to the game and goes on.".into();
        }
        drop(m);
        self.changed();
    }

    fn visual_resume(&mut self) {
        let (Some(cancel), Some(game)) = (self.visual_cancel.clone(), self.visual_game.clone()) else { return };
        self.hide();
        let profiles = self.lock().profiles.clone();
        if let Err(error) = Self::verify_after_hide(&profiles, &game) {
            self.visual_stop();
            self.lock().message = error.to_string();
            self.visual_notice(&error.to_string(), true);
            return;
        }
        {
            let mut m = self.lock();
            m.visual.paused = false;
            m.visual.state = "running".into();
            m.visual.message = "Visual workflow running. Press F9 to pause it.".into();
        }
        cancel.set_paused(false);
        self.changed();
    }

    fn visual_stop(&mut self) {
        if let Some(cancel) = &self.visual_cancel {
            cancel.cancel();
            cancel.set_paused(false);
        }
    }

    /// Drop claims of ended sessions, stop a workflow whose game went away or lost focus, and
    /// start a game's automatic workflow once per session.
    fn visual_reconcile(&mut self) {
        let (live, profiles, blocked) = {
            let m = self.lock();
            if !m.visual.error.is_empty() {
                return;
            }
            let live: BTreeSet<String> = m.sessions.games.values().map(|g| session_key(&g.0, g.1.as_ref())).collect();
            (live, m.profiles.clone(), Self::visual_blocked(&m))
        };
        let claims: BTreeSet<String> = self.claims.intersection(&live).cloned().collect();
        if claims != self.claims {
            self.claims = claims;
            self.save_claims();
        }
        if let Some(game) = self.visual_game.clone() {
            let paused = self.lock().visual.paused;
            if !live.contains(&session_key(&game.0, game.1.as_ref())) || (!paused && Self::verify_target(&profiles, Some(&game)).is_err()) {
                self.visual_stop();
            }
            return;
        }
        if blocked || popup::is_visible() {
            return;
        }
        let active = active_window();
        let automatic = {
            let m = self.lock();
            m.sessions.games.get(&active.address).filter(|g| !self.claims.contains(&session_key(&g.0, g.1.as_ref()))).and_then(|game| {
                let pattern = Self::visual_pattern(&m, game)?;
                let workflow = m.visual.store.as_ref()?.automatic(&pattern)?;
                Some((workflow.id.clone(), game.clone()))
            })
        };
        if let Some((id, game)) = automatic {
            self.visual_start(&id, Some(game), true);
        }
    }

    /// The detected game a workflow for `pattern` captures: the selected one, or the only one.
    fn visual_game_for(m: &Model, pattern: &str) -> std::result::Result<Game, String> {
        let matches: Vec<&Game> = m.sessions.games.values().filter(|g| Self::visual_pattern(m, g).as_deref() == Some(pattern)).collect();
        if let Some(current) = &m.game
            && let Some(game) = matches.iter().find(|g| g.0.address == current.0.address) {
                return Ok((*game).clone());
            }
        match matches[..] {
            [game] => Ok(game.clone()),
            [] => Err("This game is not open. Open it in GFN first.".into()),
            _ => Err("This game is open in more than one window. Close the others first.".into()),
        }
    }

    /// Capture (`reference` given) or test recognition (`test` given) in the workflow's game
    /// after hiding the popup for 3 seconds. Neither sends input.
    fn visual_image(&mut self, token: u64, pattern: String, reference: Option<(i64, i64)>, test: Option<(Workflow, Step)>) {
        let prepared = {
            let mut m = self.lock();
            if m.visual.busy {
                Err("An image operation is already running.".to_string())
            } else if test.as_ref().is_some_and(|(_, step)| step.image.is_empty()) {
                Err("Choose a template image first.".to_string())
            } else {
                Self::visual_game_for(&m, &pattern).map(|game| {
                    m.visual.busy = true;
                    (game, m.profiles.clone())
                })
            }
        };
        let (game, profiles) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => return self.visual_notice(&error, true),
        };
        let start = if test.is_some() { "Looking for the image in the game in 3 seconds… No input will be sent." } else { "Capturing the game in 3 seconds…" };
        self.visual_notice(start, false);
        self.hide();
        let (model, events) = (self.model.clone(), self.events.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            let check_live = || -> std::result::Result<(), String> {
                let m = model.lock().unwrap_or_else(|p| p.into_inner());
                let same = m.sessions.games.get(&game.0.address).is_some_and(|live| {
                    session_key(&live.0, live.1.as_ref()) == session_key(&game.0, game.1.as_ref())
                        && Self::visual_pattern(&m, live).as_deref() == Some(pattern.as_str())
                });
                if same { Ok(()) } else { Err("The recognized game session changed. No image captured.".into()) }
            };
            let window = check_live()
                .and_then(|_| Self::verify_target(&profiles, Some(&game)).map_err(|e| e.to_string()))
                .and_then(|window| check_live().map(|_| window));
            match (reference, test) {
                (_, Some((workflow, step))) => {
                    let result = window.and_then(|window| {
                        let template = {
                            let m = model.lock().unwrap_or_else(|p| p.into_inner());
                            let store = m.visual.store.as_ref().ok_or_else(|| "Visual workflows are unavailable.".to_string())?;
                            store.load_image(&step.image).map_err(|e| e.to_string())?
                        };
                        let screen = capture_window(&window).map_err(|e| e.to_string())?;
                        // The best place whatever its score, to say how close it came.
                        vision::find(&screen, &template, step.region, 0.0, Some((workflow.ref_width, workflow.ref_height)))
                            .map(|found| (found, step.threshold))
                            .map_err(|e| e.to_string())
                    });
                    let _ = events.send(Event::VisualTested(result));
                }
                (Some((width, height)), None) => {
                    let result = window.and_then(|window| {
                        let screen = capture_window(&window).map_err(|e| e.to_string())?;
                        vision::normalize(&screen, width, height).map_err(|e| e.to_string())
                    });
                    let _ = events.send(Event::VisualImage { token, result });
                }
                (None, None) => {}
            }
        });
    }

    /// An image tool finished: show the editor again with its message.
    fn image_done(&mut self, notice: (String, bool), restore: bool) {
        {
            let mut m = self.lock();
            m.visual.busy = false;
            m.visual.notice = Some(notice);
        }
        if restore {
            self.show_studio();
        }
        self.changed();
    }

    /// The Windows open or save dialog for a macro export, kept above the popup.
    fn choose_file(&mut self, exporting: bool, initial: String) {
        let title = {
            let mut m = self.lock();
            if m.vpn_panel.dialog {
                return;
            }
            m.vpn_panel.dialog = true;
            m.tr(if exporting { "Export library" } else { "Import library" })
        };
        let owner = popup::handle().map(|h| h as isize).unwrap_or(0);
        let events = self.events.clone();
        std::thread::spawn(move || {
            let filter = "JSON (*.json)\0*.json\0";
            let chosen = if exporting {
                crate::tools::dialog::save_file(owner, &title, filter, &initial, "json")
            } else {
                crate::tools::dialog::open_file(owner, &title, filter)
            };
            let _ = events.send(Event::DialogClosed);
            if let Some(path) = chosen {
                let _ = events.send(Event::FileChosen { exporting, path });
            }
        });
    }

    fn visual_import(&mut self, token: u64) {
        {
            let mut m = self.lock();
            if m.visual.busy || m.vpn_panel.dialog || m.visual.store.is_none() {
                return;
            }
            m.visual.busy = true;
            m.vpn_panel.dialog = true;
        }
        let owner = popup::handle().map(|h| h as isize).unwrap_or(0);
        let events = self.events.clone();
        let title = self.lock().tr("Import template image");
        std::thread::spawn(move || {
            let chosen = crate::tools::dialog::open_file(owner, &title, "Images (*.png;*.jpg;*.jpeg;*.bmp)\0*.png;*.jpg;*.jpeg;*.bmp\0");
            let _ = events.send(Event::DialogClosed);
            let result = match chosen {
                None => Err(String::new()),
                Some(path) => (|| {
                    let reader = gfn_core::image::ImageReader::open(&path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
                    let (width, height) = reader.into_dimensions().map_err(|e| e.to_string())?;
                    if u64::from(width) * u64::from(height) > vision::MAX_PIXELS {
                        return Err("Template is too large.".to_string());
                    }
                    Ok(gfn_core::image::open(&path).map_err(|e| e.to_string())?.to_rgb8())
                })(),
            };
            let _ = events.send(Event::VisualImported { token, result });
        });
    }

    // ----- tools -----

    /// Run `work` in the background with the popup kept open (VPN, hotspot, restart).
    fn launch_utility(&mut self, work: impl FnOnce() -> Result<String> + Send + 'static) {
        {
            let mut m = self.lock();
            if m.busy || m.visual.active {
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
            m.message = if active { "Anti-AFK is on. It moves the mouse slightly every 5 minutes." } else { "Anti-AFK is off." }.into();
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

    /// Give the hooks the current input replacements and macro keys: {chord: [(title pattern, macro id)]}.
    fn refresh_chords(&self) {
        let Some(hotkeys) = &self.hotkeys else { return };
        let mut chords: HashMap<Chord, Vec<(String, String)>> = HashMap::new();
        let m = self.lock();
        hotkeys.set_rules(gfn_core::remap::rules(&gfn_core::remap::read(m.settings.get("remaps"))));
        for mac in m.library.macros() {
            if mac.shortcut.is_empty() || !mac.enabled || mac.hidden {
                continue;
            }
            if let Some(chord) = shortcut_chord(&mac.shortcut) {
                chords.entry(chord).or_default().push((mac.title_re.clone(), mac.id.clone()));
            }
        }
        drop(m);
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
        // Controllers navigate the popup only while it has focus.
        let focused = popup::is_visible() && popup::handle().is_some_and(|h| h == gfn_windows::window::foreground());
        let navs = self.gamepads.poll(focused);
        if !navs.is_empty() {
            self.lock().nav.extend(navs);
            self.changed();
        }
        if now.duration_since(self.last_scan) >= SCAN_EVERY {
            trace("scan");
            self.scan();
            self.visual_reconcile();
            trace("afk hud");
            self.update_afk_hud_throttled();
            self.update_calibration_hud();
            self.watch_vpn();
            self.run_schedules();
            self.update_discord();
            self.cloud_tick();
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
        let playing = self.lock().busy && !self.utility_running;
        let visual_running = self.visual_cancel.is_some() && !self.lock().visual.paused;
        let input = playing || visual_running;
        self.input_active.store(input, Ordering::SeqCst);
        let busy = input || self.calibrating;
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

    // ----- Cloud save -----

    /// Read what Settings shows about cloud save: account, Google app and passphrase.
    fn cloud_refresh(&self) {
        let has_client = cloud::client().is_some();
        let (email, has_passphrase) = (cloud::signed_in().unwrap_or_default(), cloud::has_passphrase());
        let mut m = self.lock();
        m.cloud.has_client = has_client;
        m.cloud.has_passphrase = has_passphrase;
        if !m.cloud.signing_in {
            m.cloud.email = email;
        }
    }

    /// Nothing runs and the popup is closed: a cloud copy can replace this PC's files.
    fn cloud_can_apply(&self) -> bool {
        let m = self.lock();
        !popup::is_visible() && !m.busy && self.visual_cancel.is_none() && m.recording.is_none()
    }

    /// Runs with every window scan: look for changes now and then, and use a waiting cloud copy.
    fn cloud_tick(&mut self) {
        {
            let m = self.lock();
            if m.cloud.email.is_empty() || m.cloud.syncing || m.cloud.signing_in {
                return;
            }
        }
        if self.cloud_pending.is_some() {
            if self.cloud_can_apply() {
                let step = self.cloud_pending.take().unwrap();
                self.cloud_apply(step, false);
            }
            return;
        }
        let waiting = {
            let m = self.lock();
            m.cloud.conflict || m.cloud.locked.is_some()
        };
        if waiting || Instant::now() < self.cloud_next {
            return;
        }
        let check = self.cloud_checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(300));
        self.cloud_start(Force::None, check);
    }

    fn cloud_start(&mut self, force: Force, check: bool) {
        let settings = {
            let mut m = self.lock();
            if m.cloud.email.is_empty() || m.cloud.syncing {
                return;
            }
            m.cloud.syncing = check;
            m.settings.clone()
        };
        self.cloud_next = Instant::now() + Duration::from_secs(30);
        if check {
            self.cloud_checked = Some(Instant::now());
            self.changed();
        }
        let events = self.events.clone();
        std::thread::spawn(move || {
            let result = cloud::run(&settings, force, check).map_err(|e| e.to_string());
            let _ = events.send(Event::CloudSynced { result, force });
        });
    }

    fn cloud_synced(&mut self, result: std::result::Result<Option<CloudStep>, String>, force: Force) {
        let signed_in = {
            let mut m = self.lock();
            m.cloud.syncing = false;
            !m.cloud.email.is_empty()
        };
        if !signed_in {
            return;
        }
        let step = match result {
            Ok(Some(step)) => step,
            Ok(None) => return,
            Err(error) => {
                self.cloud_next = Instant::now() + Duration::from_secs(120);
                if error == cloud::SIGNED_OUT {
                    cloud::sign_out();
                    self.lock().cloud.email.clear();
                }
                self.lock().cloud.error = error;
                self.changed();
                return;
            }
        };
        {
            let mut m = self.lock();
            m.cloud.error.clear();
            m.cloud.locked = None;
            m.cloud.conflict = false;
        }
        match step.outcome {
            CloudOutcome::UpToDate | CloudOutcome::Uploaded => {
                let remote = matches!(step.outcome, CloudOutcome::UpToDate);
                self.cloud_done(&step, remote);
            }
            CloudOutcome::Download(_) => {
                if force == Force::Download || self.cloud_can_apply() {
                    self.cloud_apply(step, force == Force::Download);
                } else {
                    self.cloud_pending = Some(step);
                }
            }
            CloudOutcome::Conflict(snapshot) => {
                self.cloud_conflict = Some(*snapshot);
                self.lock().cloud.conflict = true;
            }
            CloudOutcome::Locked { wrong } => self.lock().cloud.locked = Some(wrong),
        }
        self.changed();
    }

    /// Keep the agreed state; `from_cloud`: the passphrase choice follows the cloud copy.
    fn cloud_done(&mut self, step: &CloudStep, from_cloud: bool) {
        if let Err(error) = cloud::save_state(&step.state) {
            self.lock().cloud.error = error.to_string();
            return;
        }
        let mut m = self.lock();
        m.cloud.synced_at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_secs_f64());
        if from_cloud && m.settings.bool("cloud_encrypt") != step.state.encrypted {
            let _ = m.settings.set("cloud_encrypt", json!(step.state.encrypted));
        }
    }

    /// Use the cloud copy here, then load it.
    fn cloud_apply(&mut self, step: CloudStep, forced: bool) {
        let CloudOutcome::Download(snapshot) = &step.outcome else { return };
        let settings = self.lock().settings.clone();
        // This PC changed while the copy downloaded: compare again first.
        if !forced && cloud::local_hash(&settings).as_deref() != Some(step.local_hash.as_str()) {
            self.cloud_next = Instant::now();
            return;
        }
        if let Err(error) = cloud::apply(snapshot, settings.bool("cloud_secrets")) {
            self.lock().cloud.error = error.to_string();
            self.changed();
            return;
        }
        self.cloud_reload();
        self.cloud_done(&step, true);
        // The state records the cloud copy's hash; anything only this PC has is uploaded next.
        self.cloud_next = Instant::now();
        self.lock().message = "Loaded the cloud copy.".into();
        self.changed();
    }

    /// Load the library, workflows and settings again after the files changed.
    fn cloud_reload(&mut self) {
        let config = paths::config_dir();
        let legacy = load_legacy();
        let library = Library::open(config.join("library.json"), legacy.profiles.clone());
        let settings = gfn_core::settings::Settings::load(config.join("settings.json"));
        let visual = crate::model::Visual::open(&config.join("library.json"));
        let shortcuts = settings.shortcuts();
        {
            let mut m = self.lock();
            m.legacy = legacy;
            match library {
                Ok(library) => m.library = library,
                Err(error) => m.message = format!("Detection unavailable: {error}"),
            }
            m.settings = settings;
            m.visual.store = visual.store;
            m.visual.error = visual.error;
            m.library.revision += 1;
        }
        self.profiles_stamp = profiles_stamp();
        self.set_shortcuts(shortcuts);
        self.command(Command::SettingsChanged);
    }

    fn cloud_sign_in(&mut self) {
        let client = {
            let mut m = self.lock();
            if m.cloud.signing_in {
                return;
            }
            let Some(client) = cloud::client() else {
                m.cloud.error = cloud::NO_GOOGLE_APP.into();
                drop(m);
                self.changed();
                return;
            };
            m.cloud.signing_in = true;
            m.cloud.error.clear();
            client
        };
        self.changed();
        self.cloud_cancel.store(false, Ordering::SeqCst);
        let (events, cancel) = (self.events.clone(), self.cloud_cancel.clone());
        std::thread::spawn(move || {
            let _ = events.send(Event::CloudSignedIn(cloud::sign_in(&client, &cancel).map_err(|e| e.to_string())));
        });
    }

    fn cloud_signed_in(&mut self, result: std::result::Result<String, String>) {
        {
            let mut m = self.lock();
            m.cloud.signing_in = false;
            m.cloud.conflict = false;
            m.cloud.locked = None;
            match result {
                Ok(email) => {
                    m.cloud.email = email;
                    m.cloud.error.clear();
                    m.cloud.synced_at = None;
                }
                Err(error) => m.cloud.error = error,
            }
        }
        self.cloud_pending = None;
        self.cloud_conflict = None;
        self.cloud_checked = None;
        self.cloud_next = Instant::now();
        self.changed();
    }

    fn cloud_sign_out(&mut self) {
        {
            let mut m = self.lock();
            m.cloud.email.clear();
            m.cloud.error.clear();
            m.cloud.conflict = false;
            m.cloud.locked = None;
            m.cloud.synced_at = None;
        }
        self.cloud_pending = None;
        self.cloud_conflict = None;
        std::thread::spawn(cloud::sign_out);
        self.changed();
    }

    fn cloud_passphrase(&mut self, passphrase: String) {
        match cloud::set_passphrase(Some(&passphrase)) {
            Ok(()) => {
                let mut m = self.lock();
                m.cloud.has_passphrase = true;
                m.cloud.locked = None;
                m.cloud.error.clear();
                drop(m);
                self.cloud_checked = None;
                self.cloud_start(Force::None, true);
            }
            Err(error) => self.lock().cloud.error = error.to_string(),
        }
        self.changed();
    }

    fn cloud_choose(&mut self, use_cloud: bool) {
        self.lock().cloud.conflict = false;
        if use_cloud {
            self.cloud_conflict = None;
            self.cloud_start(Force::Download, true);
            return;
        }
        if let Some(snapshot) = self.cloud_conflict.take() {
            if let Err(error) = cloud::keep_cloud_copy(&snapshot) {
                self.lock().cloud.error = error.to_string();
                self.changed();
                return;
            }
        }
        self.cloud_start(Force::Upload, true);
    }

    // ----- Discord status -----

    fn discord_shows(&self, shown: &str, status: &'static str) {
        let mut m = self.lock();
        if m.discord.shown != shown || m.discord.status != status {
            m.discord.shown = shown.into();
            m.discord.status = status;
            drop(m);
            self.changed();
        }
    }

    /// Tell Discord which game GFN runs, or clear it. Runs with every window scan.
    fn update_discord(&mut self) {
        let (enabled, title, catalog) = {
            let m = self.lock();
            let last = m.sessions.last_address.as_ref().and_then(|a| m.sessions.games.get(a));
            let game = last.into_iter().chain(m.sessions.games.values()).find(|(w, _)| w.is_gfn_window());
            (m.settings.bool("discord"), game.map(|(w, _)| w.title.clone()), m.discord.catalog.clone())
        };
        if !enabled {
            if let Some(discord) = &mut self.discord {
                discord.show(None);
            }
            self.discord_session = None;
            self.discord_shows("", "");
            return;
        }
        // The title can be missing for a moment while a game loads.
        let title = title.or_else(|| self.discord_session.as_ref().filter(|s| s.seen.elapsed() < DISCORD_GRACE).map(|s| s.title.clone()));
        let found = title.clone().unwrap_or_default();
        if self.lock().discord.title != found {
            self.lock().discord.title = found;
            self.changed();
        }
        let Some(catalog) = catalog else {
            if !self.discord_loading && Instant::now() >= self.discord_list_after {
                self.discord_loading = true;
                self.discord_shows("", "Loading Discord's game list…");
                let events = self.events.clone();
                std::thread::spawn(move || {
                    let _ = events.send(Event::DiscordList(discord::load_catalog().map_err(|e| e.to_string())));
                });
            }
            return;
        };
        let Some(title) = title else {
            self.discord_session = None;
            if let Some(discord) = &mut self.discord {
                discord.show(None);
            }
            self.discord_shows("", "Open a GFN game to show it on Discord.");
            return;
        };
        if !self.discord_loading
            && Instant::now() >= self.discord_titles_after
            && gfn_core::discord::wants_titles(&self.lock().settings, &title, &catalog)
        {
            self.discord_loading = true;
            let (events, catalog, title) = (self.events.clone(), catalog.clone(), title.clone());
            std::thread::spawn(move || {
                let _ = events.send(Event::DiscordTitles(discord::load_titles(&catalog, &title).map_err(|e| e.to_string())));
            });
        }
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(1);
        let mut presence = gfn_core::discord::presence(&self.lock().settings, &title, &catalog, now);
        let name = presence.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        // The clock restarts when another game is shown.
        let start = self.discord_session.as_ref().filter(|s| s.title == title && s.name == name).map(|s| s.start).unwrap_or(now);
        let live = self.lock().sessions.games.values().any(|(w, _)| w.title == title);
        let seen = if live { Instant::now() } else { self.discord_session.as_ref().map(|s| s.seen).unwrap_or_else(Instant::now) };
        self.discord_session = Some(DiscordSession { title, name, start, seen });
        match &mut presence {
            Ok(presence) => {
                presence.start = start;
                let events = self.events.clone();
                let discord = self.discord.get_or_insert_with(|| {
                    Discord::start(move |status| {
                        let _ = events.send(Event::DiscordStatus(status));
                    })
                });
                discord.show(Some(presence.clone()));
            }
            Err(problem) => {
                if let Some(discord) = &mut self.discord {
                    discord.show(None);
                }
                let unlisted = problem == &gfn_core::discord::Problem::Unlisted;
                let status = if unlisted && self.discord_loading { "Loading Discord's game list…" } else { problem.message() };
                self.discord_shows("", status);
            }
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
        Event::VpnProfiles { op, result } => format!("vpn profiles {} {}", *op as char, if result.is_ok() { "ok" } else { "error" }),
        Event::VpnSearchProgress(_) => "vpn search progress".into(),
        Event::VpnSearchFinished { error, .. } => format!("vpn search finished {error}"),
        Event::VpnMessage(message) => format!("vpn message {message}"),
        Event::VpnLatency { latency, .. } => format!("vpn latency {latency:?}"),
        Event::DialogClosed => "dialog closed".into(),
        Event::VisualProgress { state, step, message } => format!("visual {state} {step} {message}"),
        Event::VisualFinished => "visual finished".into(),
        Event::VisualImage { result, .. } => format!("visual image {}", if result.is_ok() { "ok" } else { "error" }),
        Event::VisualTested(result) => format!("visual tested {result:?}"),
        Event::DiscordList(result) => format!("discord list {}", if result.is_ok() { "ok" } else { "error" }),
        Event::DiscordTitles(result) => format!("discord titles {}", if result.is_ok() { "ok" } else { "error" }),
        Event::DiscordStatus(status) => format!("discord {status:?}"),
        Event::CloudSignedIn(result) => format!("cloud sign-in {}", if result.is_ok() { "ok" } else { "error" }),
        Event::CloudSynced { result, .. } => match result {
            Ok(Some(step)) => format!("cloud {}", match step.outcome {
                CloudOutcome::UpToDate => "up to date",
                CloudOutcome::Uploaded => "uploaded",
                CloudOutcome::Download(_) => "download",
                CloudOutcome::Conflict(_) => "conflict",
                CloudOutcome::Locked { .. } => "locked",
            }),
            Ok(None) => "cloud unchanged".into(),
            Err(error) => format!("cloud error {error}"),
        },
        Event::FileChosen { exporting, .. } => format!("file chosen (export {exporting})"),
        Event::VisualImported { result, .. } => format!("visual imported {}", if result.is_ok() { "ok" } else { "error" }),
    }
}

fn capture_window(window: &Window) -> Result<RgbImage> {
    let rgb = gfn_windows::capture::capture(window.x, window.y, window.width, window.height).map_err(Error::msg)?;
    RgbImage::from_raw(window.width as u32, window.height as u32, rgb).ok_or_else(|| Error::msg("Screen capture failed."))
}

/// What a running workflow uses from the app: focus checks, capture, the library, playback.
struct VisualHost {
    model: Arc<Mutex<Model>>,
    events: Sender<Event>,
    profiles: Vec<Profile>,
    game: Game,
    cancel: Arc<Cancel>,
    type_delay: i64,
    step_delay: i64,
}

impl VisualHost {
    fn lock(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl workflows::Host for VisualHost {
    fn verify(&self) -> Result<Window> {
        Controller::verify_target(&self.profiles, Some(&self.game))
    }

    fn recognize(&self, window: &Window, step: &Step, workflow: &Workflow) -> Result<Option<Detection>> {
        let template = {
            let m = self.lock();
            m.visual.store.as_ref().ok_or_else(|| Error::msg("Visual workflows are unavailable."))?.load_image(&step.image)?
        };
        let screen = capture_window(window)?;
        vision::find(&screen, &template, step.region, step.threshold, Some((workflow.ref_width, workflow.ref_height)))
    }

    fn library_macro(&self, id: &str, title: &str) -> Option<Macro> {
        let m = self.lock();
        m.library.matching(title, false).into_iter().find(|x| x.id == id && !x.hidden && x.enabled).cloned()
    }

    fn play(&self, mac: &Macro, full: bool, record: bool) -> Result<()> {
        let with_account = !mac.source_profile.is_empty() || mac.steps.iter().any(|s| s == "id");
        let profile = self.lock().library.resolved_profile(&CredentialStore, mac, with_account, None)?;
        let device = WinDevice;
        let mut runner = Runner::new(&device, || self.verify(), |_| {}, self.cancel.clone());
        let started = Instant::now();
        let result = runner.run(mac, &profile, &CredentialStore, self.type_delay, self.step_delay, full);
        if record {
            let outcome = match &result {
                Ok(()) => Outcome::Completed,
                Err(Error::Cancelled) => Outcome::Cancelled,
                Err(_) => Outcome::Failed,
            };
            let elapsed = started.elapsed().as_secs_f64();
            let _ = self.lock().history.record(&mac.id, &mac.name, outcome.history_status(), elapsed, runner.completed);
        }
        result
    }

    fn progress(&self, state: &str, step: usize, message: &str) {
        let _ = self.events.send(Event::VisualProgress { state: state.into(), step, message: message.into() });
    }
}

pub fn trace(step: &str) {
    if std::env::var_os("GFN_FLOW_TRACE").is_some() {
        eprintln!("trace: {step}");
    }
}
