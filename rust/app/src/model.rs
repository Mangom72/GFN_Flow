//! State shared by the controller thread and the UI.

use std::collections::BTreeMap;
use std::time::Instant;

use gfn_core::detection::{Game, Sessions, game_name};
use gfn_core::history::History;
use gfn_core::i18n;
use gfn_core::library::Library;
use gfn_core::profiles::{LegacyProfiles, Profile};
use gfn_core::settings::{Chord, Settings};
use gfn_core::workflows::WorkflowStore;
use gfn_windows::gamepad::Nav;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Picker,
    Studio,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Cancelled,
    Failed,
}

impl Outcome {
    pub fn history_status(self) -> &'static str {
        match self {
            Outcome::Completed => "Completed",
            Outcome::Cancelled => "Cancelled",
            Outcome::Failed => "Failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Playback {
    pub running: bool,
    pub id: String,
    pub name: String,
    pub step: usize,
    pub total: usize,
    pub repeat: i64,
    pub repeats: i64,
    pub action: &'static str,
    pub started: Instant,
    pub completed: u64,
    pub outcome: Option<Outcome>,
    pub finished_at: Option<Instant>,
}

impl Default for Playback {
    fn default() -> Self {
        Playback {
            running: false,
            id: String::new(),
            name: String::new(),
            step: 0,
            total: 0,
            repeat: 1,
            repeats: 1,
            action: "",
            started: Instant::now(),
            completed: 0,
            outcome: None,
            finished_at: None,
        }
    }
}

/// Who is waiting for a captured shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOwner {
    Settings(String),
    Macro,
    /// An input replacement: any key or side button, not only shortcuts.
    Remap,
}

/// A login macro with several accounts asks which one to use.
#[derive(Debug, Clone)]
pub struct LoginChoice {
    pub macro_id: String,
    pub full: bool,
    pub choices: Vec<(String, String)>,
}

/// What the editor asked to record, kept until the recording is merged into its draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRequest {
    pub pattern: String,
    pub width: i64,
    pub height: i64,
    pub keyboard: bool,
    pub mouse: bool,
    pub replace: bool,
    pub capacity: usize,
    /// Append mode: the draft's actions with the action delay written out as waits.
    pub prefix: Vec<String>,
    pub prefix_limit: i64,
}

impl RecordRequest {
    pub fn matches(&self, window: &gfn_core::detection::Window) -> bool {
        gfn_core::detection::gfn_app_class(&window.window_class) && gfn_core::pattern::search(&self.pattern, &window.title)
    }
}

#[derive(Debug, Clone)]
pub enum Recording {
    /// Waiting for F9 in the matching game.
    Armed(RecordRequest),
    Running { request: RecordRequest, started: Instant, count: usize, hint: Option<gfn_core::recorder::Hint> },
}

/// A finished recording for the editor to merge.
#[derive(Debug, Clone)]
pub struct RecordResult {
    pub steps: Vec<String>,
    pub reason: String,
    pub request: RecordRequest,
}

/// The F9 popup's usual lines: with a game open, and without one.
pub const CHOOSE_MESSAGE: &str = "Choose a macro to run for this game.";
pub const DEFAULT_MESSAGE: &str = "Open a GFN game to run its macros, or open the library to create one.";

/// VPN profiles and the server test, shown in Settings.
pub struct VpnPanel {
    /// The service's profile catalog; None until loaded or when the service is unavailable.
    pub catalog: Option<serde_json::Value>,
    pub pending: bool,
    /// The optional VPN service is not set up on this PC.
    pub missing: bool,
    pub error: String,
    pub testing: bool,
    /// `{}`, progress `{stage, index, total, server, rows}` or `{error}`.
    pub test: serde_json::Value,
    /// The last manual server test.
    pub report: serde_json::Value,
    /// A fresh GFN latency for the VPN button's tooltip: None while checking.
    pub latency: Option<Option<f64>>,
    pub latency_generation: u64,
    /// A file dialog is open over the popup; focus loss must not hide it.
    pub dialog: bool,
}

impl Default for VpnPanel {
    fn default() -> Self {
        VpnPanel {
            catalog: None,
            pending: false,
            missing: false,
            error: String::new(),
            testing: false,
            test: serde_json::json!({}),
            report: serde_json::json!({}),
            latency: None,
            latency_generation: 0,
            dialog: false,
        }
    }
}

/// Cloud save, for Settings.
#[derive(Default)]
pub struct CloudPanel {
    /// The signed-in Google account; empty when signed out.
    pub email: String,
    pub signing_in: bool,
    pub syncing: bool,
    /// The last problem, as an English text to translate; empty when none.
    pub error: String,
    /// Unix time of the last sync that finished.
    pub synced_at: Option<f64>,
    /// This PC and the cloud copy both changed; the user chooses.
    pub conflict: bool,
    /// The cloud copy is locked: Some(true) when this PC's passphrase is wrong.
    pub locked: Option<bool>,
    pub has_passphrase: bool,
    /// A Google app (OAuth client) is set up or built in.
    pub has_client: bool,
}

/// What Discord shows, for Settings and the picker.
#[derive(Default)]
pub struct DiscordPanel {
    /// Discord's game list; None until loaded.
    pub catalog: Option<std::sync::Arc<gfn_core::discord::Catalog>>,
    /// The window title of the GFN game the status is about; empty without one.
    pub title: String,
    /// The game Discord shows; empty when it shows none.
    pub shown: String,
    /// Why it shows none.
    pub status: &'static str,
}

/// Something an image tool produced for the workflow editor, tagged with its request.
pub enum Delivered {
    /// A capture of the game, scaled to the reference size, to crop.
    Image(gfn_core::image::RgbImage),
    /// The file name of an imported template.
    Imported(String),
}

/// Visual workflows: the store and the running workflow, as the Python app's
/// VisualIntegration.
pub struct Visual {
    /// None when workflows.json cannot be read; `error` says why and the file is left alone.
    pub store: Option<WorkflowStore>,
    pub error: String,
    /// idle, running, paused, waiting, … as the runner reports it.
    pub state: String,
    pub step: usize,
    pub message: String,
    pub active: bool,
    pub paused: bool,
    /// A capture, test or import is running.
    pub busy: bool,
    pub delivered: Option<(u64, Delivered)>,
    /// A message for the editor: (text, error).
    pub notice: Option<(String, bool)>,
}

impl Visual {
    pub fn open(library: &std::path::Path) -> Self {
        let (store, error) = match WorkflowStore::open(library) {
            Ok(store) => (Some(store), String::new()),
            Err(error) => (None, format!("Workflow storage unavailable: {error}. Original file preserved.")),
        };
        let state = if error.is_empty() { "idle" } else { "failed" };
        Visual {
            store,
            message: error.clone(),
            error,
            state: state.into(),
            step: 0,
            active: false,
            paused: false,
            busy: false,
            delivered: None,
            notice: None,
        }
    }
}

pub struct Model {
    pub settings: Settings,
    pub library: Library,
    pub history: History,
    pub legacy: LegacyProfiles,
    /// Legacy profiles plus a detection rule for every saved game.
    pub profiles: Vec<Profile>,
    pub sessions: Sessions,
    pub game: Option<Game>,
    pub message: String,
    pub view: View,
    /// The page Settings was opened from, which Back returns to (settings_return).
    pub settings_return: View,
    pub visible: bool,
    pub busy: bool,
    pub playback: Playback,
    /// A macro queued to run on the next F9 in its game.
    pub pending: Option<String>,
    pub vpn: Option<bool>,
    pub afk: Option<bool>,
    /// The app-wide shortcuts in effect.
    pub shortcuts: BTreeMap<String, String>,
    pub capture: Option<CaptureOwner>,
    pub captured: Option<Chord>,
    pub captured_input: Option<String>,
    pub login_choice: Option<LoginChoice>,
    /// Bumped whenever the popup should reset to its first page.
    pub reset_seq: u64,
    /// A page the UI should switch to on its next frame.
    pub requested_view: Option<View>,
    pub startup_warning: bool,
    pub recording: Option<Recording>,
    pub record_result: Option<RecordResult>,
    /// A recording waits for review: the next open shows the editor.
    pub record_review: bool,
    /// A message for the editor's recording panel.
    pub record_notice: Option<String>,
    pub vpn_panel: VpnPanel,
    pub discord: DiscordPanel,
    pub cloud: CloudPanel,
    /// A dev copy started by Run-Dev.local.ps1 (GFN_FLOW_DEV set): the window says so.
    pub dev: bool,
    pub visual: Visual,
    /// Controller navigation for the popup, applied as key presses on the next frame.
    pub nav: Vec<Nav>,
    /// The picker asked Macro Studio for a new macro of this game with recording armed.
    pub record_new: bool,
    /// Waiting for F9 in the matching game to capture the pointer as a click position.
    pub point_capture: Option<RecordRequest>,
    /// The captured click position, for the editor that asked.
    pub captured_point: Option<(i64, i64)>,
    /// A test snapshot of the popup to save (`gfn-flow snap:<name>`).
    pub snapshot: Option<String>,
    /// Test clicks (`gfn-flow click:<x>,<y>`), in logical points.
    pub test_clicks: Vec<(f32, f32)>,
    /// Test scrolls (`gfn-flow wheel:<x>,<y>,<dy>`), in logical points.
    pub test_wheels: Vec<(f32, f32, f32)>,
    /// Drags to send: from x, y to x, y.
    pub test_drags: Vec<[f32; 4]>,
    /// Debug builds: typed text ("t:…") and named keys ("k:Enter") for test drives.
    pub test_keys: Vec<String>,
    /// A file picked in the import / export dialog: (exporting, path), taken by Macro Studio.
    pub chosen_file: Option<(bool, String)>,
}

impl Model {
    pub fn tr(&self, text: &str) -> String {
        self.format_shortcuts(&i18n::tr(self.settings.language(), text))
    }

    pub fn shortcut_name(&self, action: &str) -> String {
        self.shortcuts.get(action).cloned().unwrap_or_default()
    }

    /// Replace the default keys in hint text with the keys in effect.
    pub fn format_shortcuts(&self, text: &str) -> String {
        if !text.contains('F') {
            return text.to_string();
        }
        let unset = if self.settings.language() == "ko" { "단축키 없음" } else { "no shortcut" };
        let mut out = String::with_capacity(text.len());
        let chars: Vec<char> = text.chars().collect();
        let mut index = 0;
        while index < chars.len() {
            let boundary_before = index == 0 || !chars[index - 1].is_ascii_alphanumeric();
            if chars[index] == 'F' && boundary_before {
                let rest: String = chars[index + 1..].iter().take(2).collect();
                let (number, length) = if rest.starts_with("12") || rest.starts_with("10") {
                    (&rest[..2], 2)
                } else if rest.starts_with('9') {
                    ("9", 1)
                } else {
                    ("", 0)
                };
                let after = chars.get(index + 1 + length);
                if length > 0 && !after.is_some_and(|c| c.is_ascii_digit()) {
                    let action = match number {
                        "9" => "picker",
                        "10" => "vpn",
                        _ => "hotspot",
                    };
                    let key = self.shortcut_name(action);
                    out.push_str(if key.is_empty() { unset } else { &key });
                    index += 1 + length;
                    continue;
                }
            }
            out.push(chars[index]);
            index += 1;
        }
        out
    }

    pub fn app_shortcuts(&self) -> std::collections::BTreeSet<String> {
        self.shortcuts.values().filter(|l| !l.is_empty()).cloned().collect()
    }

    /// The game name for the F9 popup title: the name chosen for Discord when Settings asks for it.
    pub fn shown_game_title(&self) -> Option<String> {
        let (window, _) = self.game.as_ref()?;
        Some(gfn_core::discord::popup_name(&self.settings, &window.title).unwrap_or_else(|| game_name(&window.title)))
    }

    pub fn armed(&self) -> bool {
        matches!(self.recording, Some(Recording::Armed(_)))
    }

    pub fn warning(&self) -> bool {
        self.message.starts_with("Action stopped:") || self.message.starts_with("Detection unavailable:")
    }
}
