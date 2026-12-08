//! Visual workflows (workflows.json beside library.json, images in visual-images/): steps that
//! wait for an image on the game screen and then click, press a key, wait or run a macro.
//! Same file format, rules and playback as the Python app's visual_workflows.py.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::RgbImage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::detection::{Window, pattern_matches, round_half_even};
use crate::keys::key_codes;
use crate::library::{Macro, atomic_write, new_id, new_macro};
use crate::pattern;
use crate::runner::Cancel;
use crate::vision::{Detection, MAX_PIXELS};
use crate::{Error, Result};

fn threshold() -> f64 {
    0.9
}
fn confirm() -> i64 {
    2
}
fn timeout() -> f64 {
    30.0
}
fn stop() -> String {
    "stop".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Action {
    Click {
        #[serde(default)]
        x: f64,
        #[serde(default)]
        y: f64,
        /// Click the center of the image the step found, plus `offset`.
        #[serde(default)]
        detected: bool,
        #[serde(default)]
        offset: [f64; 2],
    },
    Key {
        key: String,
    },
    Wait {
        seconds: f64,
    },
    Macro {
        macro_id: String,
        #[serde(default)]
        full: bool,
    },
}

impl Action {
    pub fn kind(&self) -> &'static str {
        match self {
            Action::Click { .. } => "click",
            Action::Key { .. } => "key",
            Action::Wait { .. } => "wait",
            Action::Macro { .. } => "macro",
        }
    }

    /// A new action of `kind`, with the editor's defaults.
    pub fn new(kind: &str) -> Action {
        match kind {
            "key" => Action::Key { key: "Enter".into() },
            "wait" => Action::Wait { seconds: 1.0 },
            "macro" => Action::Macro { macro_id: String::new(), full: false },
            _ => Action::Click { x: 0.0, y: 0.0, detected: false, offset: [0.0, 0.0] },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    /// always, image or delay.
    pub condition: String,
    #[serde(default)]
    pub image: String,
    /// x, y, width, height in reference coordinates.
    #[serde(default)]
    pub region: Option<[i64; 4]>,
    #[serde(default = "threshold")]
    pub threshold: f64,
    /// Consecutive matches at the same place before the step acts.
    #[serde(default = "confirm")]
    pub confirm: i64,
    /// Seconds; 0 waits forever.
    #[serde(default = "timeout")]
    pub timeout: f64,
    /// stop or skip, when the image does not appear in time.
    #[serde(default = "stop")]
    pub failure: String,
    #[serde(default)]
    pub delay: f64,
    pub actions: Vec<Action>,
}

impl Default for Step {
    fn default() -> Self {
        Step {
            name: "New step".into(),
            condition: "always".into(),
            image: String::new(),
            region: None,
            threshold: 0.9,
            confirm: 2,
            timeout: 30.0,
            failure: "stop".into(),
            delay: 0.0,
            actions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    /// The game's title pattern, as in the macro library.
    pub game: String,
    pub automatic: bool,
    pub ref_width: i64,
    pub ref_height: i64,
    pub steps: Vec<Step>,
}

pub fn new_workflow(pattern: &str) -> Workflow {
    Workflow {
        id: new_id(),
        name: "New workflow".into(),
        game: pattern.into(),
        automatic: false,
        ref_width: 1920,
        ref_height: 1080,
        steps: Vec::new(),
    }
}

fn range(value: f64, low: f64, high: f64) -> Result<f64> {
    if !value.is_finite() || value < low || value > high {
        return Err(Error::msg("Invalid numeric value or out-of-range workflow field."));
    }
    Ok(value)
}

fn word(text: &str, extra: &[char]) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_' || extra.contains(&c))
}

fn image_name(name: &str) -> bool {
    word(name, &['.', '-']) && name != "." && name != ".."
}

pub fn validate(workflow: &Workflow) -> Result<()> {
    for (field, value, limit) in [("id", &workflow.id, 128), ("name", &workflow.name, 100), ("game", &workflow.game, 300)] {
        if value.trim().is_empty() || value.chars().count() > limit {
            return Err(Error::msg(format!("Invalid workflow {field}.")));
        }
    }
    if !word(&workflow.id, &['-']) {
        return Err(Error::msg("Invalid workflow ID."));
    }
    if !pattern::is_valid(&workflow.game) {
        return Err(Error::msg("Invalid game pattern."));
    }
    let width = range(workflow.ref_width as f64, 1.0, 10000.0)?;
    let height = range(workflow.ref_height as f64, 1.0, 10000.0)?;
    if (width * height) as u64 > MAX_PIXELS {
        return Err(Error::msg("Reference geometry is too large."));
    }
    if workflow.steps.len() > 1000 {
        return Err(Error::msg("Expected up to 1000 steps."));
    }
    for step in &workflow.steps {
        if step.name.chars().count() > 100 {
            return Err(Error::msg("Every step needs a name."));
        }
        if !["always", "image", "delay"].contains(&step.condition.as_str()) || !["stop", "skip"].contains(&step.failure.as_str()) {
            return Err(Error::msg("Invalid step condition or failure policy."));
        }
        if !step.image.is_empty() && !image_name(&step.image) {
            return Err(Error::msg("Invalid image filename."));
        }
        if step.condition == "image" && step.image.is_empty() {
            return Err(Error::msg("Image condition needs an image."));
        }
        range(step.threshold, 0.0, 1.0)?;
        range(step.confirm as f64, 1.0, 1000.0)?;
        range(step.timeout, 0.0, 86400.0)?;
        range(step.delay, 0.0, 600.0)?;
        if let Some([x, y, w, h]) = step.region {
            for v in [x, y, w, h] {
                range(v as f64, 0.0, 10000.0)?;
            }
            if w == 0 || h == 0 || (x + w) as f64 > width || (y + h) as f64 > height {
                return Err(Error::msg("Region exceeds reference geometry."));
            }
        }
        if step.actions.len() > 1000 {
            return Err(Error::msg("Expected an action list."));
        }
        for action in &step.actions {
            match action {
                Action::Click { x, y, offset, .. } => {
                    range(*x, 0.0, width)?;
                    range(*y, 0.0, height)?;
                    for v in offset {
                        range(*v, -10000.0, 10000.0)?;
                    }
                }
                Action::Key { key } => {
                    key_codes(key)?;
                }
                Action::Wait { seconds } => {
                    range(*seconds, 0.0, 600.0)?;
                }
                Action::Macro { macro_id, .. } => {
                    if !word(macro_id, &['-']) || macro_id.chars().count() > 128 {
                        return Err(Error::msg("Invalid macro reference."));
                    }
                }
            }
        }
    }
    Ok(())
}

/// The workflows file and its template images.
pub struct WorkflowStore {
    pub path: PathBuf,
    pub images_dir: PathBuf,
    workflows: Vec<Workflow>,
}

impl WorkflowStore {
    /// Open the store beside `library` (library.json). A file this version cannot read is an
    /// error and is never overwritten.
    pub fn open(library: &Path) -> Result<Self> {
        let path = library.with_file_name("workflows.json");
        let images_dir = library.with_file_name("visual-images");
        let data: Value = if path.exists() { serde_json::from_str(&std::fs::read_to_string(&path)?)? } else { json!({"version": 1, "workflows": []}) };
        let list = match (data.get("version").and_then(Value::as_i64), data.get("workflows")) {
            (Some(1), Some(Value::Array(list))) => list.clone(),
            _ => return Err(Error::msg("Unsupported workflow file; original preserved.")),
        };
        let mut workflows: Vec<Workflow> = Vec::new();
        for value in list {
            let workflow: Workflow = serde_json::from_value(value).map_err(|e| Error::msg(format!("Invalid workflow: {e}")))?;
            validate(&workflow)?;
            if workflows.iter().any(|w| w.id == workflow.id) {
                return Err(Error::msg("Duplicate workflow ID."));
            }
            workflows.push(workflow);
        }
        Ok(WorkflowStore { path, images_dir, workflows })
    }

    pub fn workflows(&self) -> &[Workflow] {
        &self.workflows
    }

    pub fn get(&self, id: &str) -> Option<&Workflow> {
        self.workflows.iter().find(|w| w.id == id)
    }

    fn write(&self, workflows: &[Workflow]) -> Result<()> {
        atomic_write(&self.path, &json!({"version": 1, "workflows": workflows}))
    }

    /// Save `workflow`; an automatic one replaces the game's previous automatic workflow.
    pub fn put(&mut self, workflow: Workflow) -> Result<Workflow> {
        validate(&workflow)?;
        let mut workflows: Vec<Workflow> = self.workflows.iter().filter(|w| w.id != workflow.id).cloned().collect();
        if workflow.automatic {
            for other in workflows.iter_mut().filter(|w| w.game == workflow.game) {
                other.automatic = false;
            }
        }
        workflows.push(workflow.clone());
        self.write(&workflows)?;
        self.workflows = workflows;
        Ok(workflow)
    }

    pub fn delete(&mut self, id: &str) -> Result<()> {
        let workflows: Vec<Workflow> = self.workflows.iter().filter(|w| w.id != id).cloned().collect();
        self.write(&workflows)?;
        self.workflows = workflows;
        Ok(())
    }

    pub fn automatic(&self, pattern: &str) -> Option<&Workflow> {
        self.workflows.iter().find(|w| w.game == pattern && w.automatic)
    }

    pub fn image_path(&self, name: &str) -> Result<PathBuf> {
        if !image_name(name) {
            return Err(Error::msg("Invalid image filename."));
        }
        Ok(self.images_dir.join(name))
    }

    pub fn load_image(&self, name: &str) -> Result<RgbImage> {
        let path = self.image_path(name)?;
        let reader = image::ImageReader::open(&path)?.with_guessed_format()?;
        let (width, height) = reader.into_dimensions().map_err(|e| Error::msg(e.to_string()))?;
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(Error::msg("Template is too large; original image preserved."));
        }
        Ok(image::open(&path).map_err(|e| Error::msg(e.to_string()))?.to_rgb8())
    }

    /// Store an image file as a new RGB PNG template; returns its file name.
    pub fn import_image(&self, path: &Path) -> Result<String> {
        let reader = image::ImageReader::open(path)?.with_guessed_format()?;
        let (width, height) = reader.into_dimensions().map_err(|e| Error::msg(e.to_string()))?;
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(Error::msg("Template is too large."));
        }
        let image = image::open(path).map_err(|e| Error::msg(e.to_string()))?.to_rgb8();
        self.save_image(&image)
    }

    pub fn save_image(&self, image: &RgbImage) -> Result<String> {
        if u64::from(image.width()) * u64::from(image.height()) > MAX_PIXELS || image.width() == 0 || image.height() == 0 {
            return Err(Error::msg("Template is too large."));
        }
        std::fs::create_dir_all(&self.images_dir)?;
        let name = format!("{}.png", new_id());
        let path = self.image_path(&name)?;
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        let mut writer = std::io::BufWriter::new(file);
        image.write_to(&mut writer, image::ImageFormat::Png).map_err(|e| Error::msg(e.to_string()))?;
        Ok(name)
    }
}

/// What a running workflow needs from the app.
pub trait Host {
    /// The focused game window, or an error when it is no longer the workflow's game.
    fn verify(&self) -> Result<Window>;
    fn recognize(&self, window: &Window, step: &Step, workflow: &Workflow) -> Result<Option<Detection>>;
    /// A visible, enabled library macro that matches `title`.
    fn library_macro(&self, id: &str, title: &str) -> Option<Macro>;
    /// Play a macro with the shared cancel signal; `record` adds it to the run history.
    fn play(&self, m: &Macro, full: bool, record: bool) -> Result<()>;
    /// running, waiting, waiting-macro, executing, skipped, completed-step, completed,
    /// cancelled or failed; `step` is the step index (the completed count at the end).
    fn progress(&self, state: &str, step: usize, message: &str);
}

pub struct WorkflowRunner<'a> {
    host: &'a dyn Host,
    pub cancel: Arc<Cancel>,
    pub completed: usize,
    started: Instant,
    paused: Cell<Duration>,
}

impl<'a> WorkflowRunner<'a> {
    pub fn new(host: &'a dyn Host, cancel: Arc<Cancel>) -> Self {
        WorkflowRunner { host, cancel, completed: 0, started: Instant::now(), paused: Cell::new(Duration::ZERO) }
    }

    fn check(&self) -> Result<Window> {
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let start = Instant::now();
        self.cancel.wait_while_paused()?;
        self.paused.set(self.paused.get() + start.elapsed());
        self.host.verify()
    }

    /// Seconds since the start, not counting time spent paused.
    fn clock(&self) -> f64 {
        (self.started.elapsed().saturating_sub(self.paused.get())).as_secs_f64()
    }

    fn wait(&self, seconds: f64) -> Result<()> {
        let deadline = self.clock() + seconds;
        loop {
            self.check()?;
            let remaining = deadline - self.clock();
            if remaining <= 0.0 {
                return Ok(());
            }
            if self.cancel.sleep(Duration::from_secs_f64(remaining.min(0.05))) {
                return Err(Error::Cancelled);
            }
        }
    }

    pub fn run(&mut self, workflow: &Workflow) -> Result<()> {
        let result = self.execute(workflow);
        if let Err(error) = &result {
            let state = if matches!(error, Error::Cancelled) { "cancelled" } else { "failed" };
            self.host.progress(state, self.completed, &error.to_string());
        }
        result
    }

    fn execute(&mut self, workflow: &Workflow) -> Result<()> {
        validate(workflow)?;
        self.completed = 0;
        self.host.progress("running", 0, &workflow.name);
        'steps: for (index, step) in workflow.steps.iter().enumerate() {
            let window = self.check()?;
            if !pattern_matches(&workflow.game, &window.title) {
                return Err(Error::msg("Active game does not match workflow."));
            }
            self.host.progress("waiting", index, &step.name);
            let mut detected: Option<Detection> = None;
            if step.condition == "delay" {
                self.wait(step.delay)?;
            } else if step.condition == "image" {
                let start = self.clock();
                let mut stable = 0;
                let mut previous: Option<(f64, f64)> = None;
                loop {
                    let window = self.check()?;
                    let began = Instant::now();
                    detected = self.host.recognize(&window, step, workflow)?;
                    let elapsed = began.elapsed().as_secs_f64();
                    self.check()?;
                    if step.timeout > 0.0 && self.clock() - start >= step.timeout {
                        if step.failure == "skip" {
                            self.host.progress("skipped", index, "Image condition timed out.");
                            continue 'steps;
                        }
                        return Err(Error::msg(format!("Image condition timed out: {}", step.name)));
                    }
                    if let Some(found) = detected {
                        let point = (found.x, found.y);
                        stable = match previous {
                            Some(p) if ((p.0 - point.0).powi(2) + (p.1 - point.1).powi(2)).sqrt() <= 3.0 => stable + 1,
                            _ => 1,
                        };
                        previous = Some(point);
                    } else {
                        stable = 0;
                        previous = None;
                    }
                    if stable >= step.confirm {
                        break;
                    }
                    let mut interval = (3.0 * elapsed).max(0.5);
                    if step.timeout > 0.0 {
                        interval = interval.min((step.timeout - (self.clock() - start)).max(0.0));
                    }
                    self.wait(interval)?;
                }
            }
            for action in &step.actions {
                let window = self.check()?;
                if let Action::Macro { macro_id, full } = action {
                    let found = self.host.library_macro(macro_id, &window.title).filter(|m| m.title_re == workflow.game);
                    let Some(m) = found else {
                        return Err(Error::msg("Referenced macro is missing, disabled, hidden, or belongs to another game."));
                    };
                    self.host.progress("waiting-macro", index, &m.name);
                    self.host.play(&m, *full, true)?;
                    continue;
                }
                self.host.progress("executing", index, action.kind());
                let value = match action {
                    Action::Wait { seconds } => format!("wait:{}", round_half_even(seconds * 1000.0)),
                    Action::Key { key } => format!("key:{key}"),
                    Action::Click { x, y, detected: use_detected, offset } => {
                        let (mut x, mut y) = (*x, *y);
                        if *use_detected {
                            let Some(found) = detected else {
                                return Err(Error::msg("Detected click requires a successful image condition."));
                            };
                            (x, y) = (found.x, found.y);
                        }
                        let x = round_half_even(x + offset[0]);
                        let y = round_half_even(y + offset[1]);
                        range(f64::from(x), 0.0, workflow.ref_width as f64)?;
                        range(f64::from(y), 0.0, workflow.ref_height as f64)?;
                        format!("click:{x},{y}")
                    }
                    Action::Macro { .. } => unreachable!(),
                };
                let mut m = new_macro("normal")?;
                m.game = workflow.name.clone();
                m.title_re = workflow.game.clone();
                m.ref_width = workflow.ref_width;
                m.ref_height = workflow.ref_height;
                m.step_delay = 0;
                m.steps = vec![value];
                self.host.play(&m, false, false)?;
            }
            self.completed += 1;
            self.host.progress("completed-step", index, &step.name);
        }
        self.host.progress("completed", self.completed, &workflow.name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;

    fn window(title: &str) -> Window {
        Window { address: "1.2".into(), title: title.into(), window_class: "geforcenow".into(), x: 0, y: 0, width: 1920, height: 1080 }
    }

    fn workflow(steps: Vec<Step>) -> Workflow {
        Workflow { steps, game: "(?i)Zenless".into(), ..new_workflow("x") }
    }

    #[derive(Default)]
    struct Fake {
        detections: RefCell<VecDeque<Option<Detection>>>,
        played: RefCell<Vec<(Vec<String>, bool, bool)>>,
        progress: RefCell<Vec<(String, usize, String)>>,
        macros: Vec<Macro>,
        title: String,
    }

    impl Host for Fake {
        fn verify(&self) -> Result<Window> {
            Ok(window(&self.title))
        }
        fn recognize(&self, _: &Window, _: &Step, _: &Workflow) -> Result<Option<Detection>> {
            Ok(self.detections.borrow_mut().pop_front().unwrap_or(None))
        }
        fn library_macro(&self, id: &str, _: &str) -> Option<Macro> {
            self.macros.iter().find(|m| m.id == id).cloned()
        }
        fn play(&self, m: &Macro, full: bool, record: bool) -> Result<()> {
            self.played.borrow_mut().push((m.steps.clone(), full, record));
            Ok(())
        }
        fn progress(&self, state: &str, step: usize, message: &str) {
            self.progress.borrow_mut().push((state.into(), step, message.into()));
        }
    }

    fn fake() -> Fake {
        Fake { title: "Zenless Zone Zero on GeForce NOW".into(), ..Fake::default() }
    }

    #[test]
    fn validation_matches_the_python_rules() {
        let mut w = workflow(vec![Step { actions: vec![Action::new("click"), Action::new("key"), Action::new("wait")], ..Step::default() }]);
        validate(&w).unwrap();
        w.steps[0].condition = "image".into();
        assert!(validate(&w).is_err(), "image condition without an image");
        w.steps[0].image = "../x.png".into();
        assert!(validate(&w).is_err());
        w.steps[0].image = "a1.png".into();
        validate(&w).unwrap();
        w.steps[0].region = Some([1900, 0, 40, 10]);
        assert!(validate(&w).is_err(), "region past the reference width");
        w.steps[0].region = Some([0, 0, 40, 10]);
        w.steps[0].actions.push(Action::Key { key: "NoSuchKey".into() });
        assert!(validate(&w).is_err());
        w.steps[0].actions.pop();
        w.id = "bad id".into();
        assert!(validate(&w).is_err());
        w.id = "abc-123".into();
        w.ref_width = 0;
        assert!(validate(&w).is_err());
    }

    #[test]
    fn store_round_trips_and_keeps_one_automatic_workflow_per_game() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.json");
        let mut store = WorkflowStore::open(&library).unwrap();
        let mut a = workflow(vec![Step::default()]);
        a.automatic = true;
        let mut b = workflow(Vec::new());
        b.automatic = true;
        store.put(a.clone()).unwrap();
        store.put(b.clone()).unwrap();
        let store = WorkflowStore::open(&library).unwrap();
        assert_eq!(store.workflows().len(), 2);
        assert!(!store.get(&a.id).unwrap().automatic);
        assert_eq!(store.automatic("(?i)Zenless").unwrap().id, b.id);
        let text = std::fs::read_to_string(dir.path().join("workflows.json")).unwrap();
        let data: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(data["version"], 1);
        assert_eq!(data["workflows"][0]["steps"][0]["region"], Value::Null);
    }

    #[test]
    fn store_reads_python_files_and_refuses_unknown_versions() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.json");
        let python = r#"{"version": 1, "workflows": [{"id": "0f1e", "name": "Daily", "game": "(?i)Zenless", "automatic": false,
            "ref_width": 1920, "ref_height": 1080, "steps": [{"name": "Wait", "condition": "image", "image": "a.png", "region": [0, 0, 100, 50],
            "threshold": 0.9, "confirm": 2, "timeout": 30, "failure": "skip", "delay": 0,
            "actions": [{"type": "click", "x": 0, "y": 0, "detected": true, "offset": [5, -5]}, {"type": "macro", "macro_id": "m1", "full": false}]}]}]}"#;
        std::fs::write(dir.path().join("workflows.json"), python).unwrap();
        let store = WorkflowStore::open(&library).unwrap();
        let step = &store.workflows()[0].steps[0];
        assert_eq!(step.region, Some([0, 0, 100, 50]));
        assert_eq!(step.actions[0], Action::Click { x: 0.0, y: 0.0, detected: true, offset: [5.0, -5.0] });
        std::fs::write(dir.path().join("workflows.json"), r#"{"version": 2, "workflows": []}"#).unwrap();
        assert!(WorkflowStore::open(&library).is_err());
    }

    #[test]
    fn images_are_stored_as_png_templates() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkflowStore::open(&dir.path().join("library.json")).unwrap();
        let image = RgbImage::from_pixel(4, 3, image::Rgb([1, 2, 3]));
        let name = store.save_image(&image).unwrap();
        assert!(name.ends_with(".png"));
        assert_eq!(store.load_image(&name).unwrap(), image);
        let again = store.import_image(&store.image_path(&name).unwrap()).unwrap();
        assert_ne!(again, name);
        assert!(store.image_path("..").is_err());
    }

    #[test]
    fn runs_actions_in_order_through_temporary_macros() {
        let host = fake();
        let w = workflow(vec![Step {
            actions: vec![Action::Key { key: "Enter".into() }, Action::Wait { seconds: 0.25 }, Action::Click { x: 10.0, y: 20.0, detected: false, offset: [0.0, 0.0] }],
            ..Step::default()
        }]);
        let mut runner = WorkflowRunner::new(&host, Cancel::new());
        runner.run(&w).unwrap();
        let played: Vec<String> = host.played.borrow().iter().map(|p| p.0[0].clone()).collect();
        assert_eq!(played, ["key:Enter", "wait:250", "click:10,20"]);
        assert_eq!(runner.completed, 1);
        assert_eq!(host.progress.borrow().last().unwrap().0, "completed");
    }

    #[test]
    fn image_steps_need_stable_matches_then_click_the_detection() {
        let host = fake();
        let found = |x| Some(Detection { x, y: 50.0, score: 0.95 });
        host.detections.borrow_mut().extend([found(100.0), None, found(100.0), found(101.0)]);
        let w = workflow(vec![Step {
            condition: "image".into(),
            image: "a.png".into(),
            confirm: 2,
            actions: vec![Action::Click { x: 0.0, y: 0.0, detected: true, offset: [4.0, -4.0] }],
            ..Step::default()
        }]);
        // Three waits of 0.5 s between recognitions.
        WorkflowRunner::new(&host, Cancel::new()).run(&w).unwrap();
        assert_eq!(host.played.borrow()[0].0, ["click:105,46"]);
        assert!(host.detections.borrow().is_empty());
    }

    #[test]
    fn a_timed_out_image_skips_or_stops() {
        let host = fake();
        let mut step = Step { condition: "image".into(), image: "a.png".into(), timeout: 0.01, failure: "skip".into(), ..Step::default() };
        step.actions.push(Action::new("key"));
        let mut w = workflow(vec![step, Step { actions: vec![Action::new("wait")], ..Step::default() }]);
        w.steps[1].actions[0] = Action::Wait { seconds: 0.0 };
        let mut runner = WorkflowRunner::new(&host, Cancel::new());
        runner.run(&w).unwrap();
        assert_eq!(runner.completed, 1, "the skipped step does not count");
        assert_eq!(host.played.borrow().len(), 1);
        assert!(host.progress.borrow().iter().any(|p| p.0 == "skipped"));
        w.steps[0].failure = "stop".into();
        let error = WorkflowRunner::new(&host, Cancel::new()).run(&w).unwrap_err();
        assert!(error.to_string().contains("Image condition timed out"));
        assert_eq!(host.progress.borrow().last().unwrap().0, "failed");
    }

    #[test]
    fn macros_must_belong_to_the_workflow_game() {
        let mut host = fake();
        let mut m = new_macro("normal").unwrap();
        m.title_re = "(?i)Other".into();
        host.macros.push(m.clone());
        let w = workflow(vec![Step { actions: vec![Action::Macro { macro_id: m.id.clone(), full: true }], ..Step::default() }]);
        assert!(WorkflowRunner::new(&host, Cancel::new()).run(&w).is_err());
        host.macros[0].title_re = "(?i)Zenless".into();
        WorkflowRunner::new(&host, Cancel::new()).run(&w).unwrap();
        assert!(host.played.borrow()[0].1);
        assert!(host.played.borrow()[0].2, "library macros are recorded in the history");
    }

    #[test]
    fn a_different_game_or_cancel_stops_the_workflow() {
        let mut host = fake();
        host.title = "Another game on GeForce NOW".into();
        let w = workflow(vec![Step::default()]);
        assert!(WorkflowRunner::new(&host, Cancel::new()).run(&w).is_err());
        host.title = "Zenless Zone Zero on GeForce NOW".into();
        let cancel = Cancel::new();
        cancel.cancel();
        assert!(matches!(WorkflowRunner::new(&host, cancel).run(&w), Err(Error::Cancelled)));
        assert_eq!(host.progress.borrow().last().unwrap().0, "cancelled");
    }
}
