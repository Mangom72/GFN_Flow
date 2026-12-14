//! Macro Studio's Visual Workflows tab: a list of workflows, and an editor for one of them. Edits
//! stay a draft until Save; Start runs the saved one in its game. Capture and recognition tests
//! hide the popup for 3 seconds and never send input.

use eframe::egui::{self, RichText};
use egui::class::HasClasses as _;
use gfn_core::i18n::format as fill;
use gfn_core::image::RgbImage;
use gfn_core::keys::key_codes;
use gfn_core::library::{Library, new_id};
use gfn_core::workflows::{Action, Step, Workflow, new_workflow};

use super::{
    ACCENT, DANGER, DANGER_CLASS, LINE, MUTED, Page, REFERENCE_INFO, SURFACE, TEXT, bar_section, check, combo, expander, field_label, help, icon_button,
    labeled, muted, primary, section,
};
use crate::controller::Command;
use crate::model::{Delivered, RecordRequest};

const VISUAL_INFO: &str = "A workflow watches the game screen for an image you capture, such as a button. When it appears, GFN Flow clicks it, presses a key or runs one of your macros. Use it for things that appear at unpredictable times. Images are compared on this PC only and are never sent anywhere.";
const AUTOMATIC_INFO: &str = "It starts once each time the game is opened, when the game is in front. The login that the first F9 runs is then not started by itself.\nOnly one workflow per game can start by itself: saving this one turns it off for the others.";
const SIMILAR_INFO: &str = "How much the screen must look like the image. Lower it if the image is on screen but not found. Too low a value can find the wrong place.";
const CONFIRM_INFO: &str = "How many times in a row the image must be found in the same place. A higher number waits until a moving image has stopped.";

/// What waits for an answer before an edited draft is thrown away.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Leave,
    Delete,
}

#[derive(Default)]
pub struct State {
    draft: Option<Workflow>,
    /// The draft as it was opened or last saved; None for a copy that was never saved.
    clean: Option<Workflow>,
    ask: Option<Ask>,
    /// A workflow was just opened: show it from the top.
    from_top: bool,
    step: usize,
    action: usize,
    /// The template or capture shown, and the file it came from ("" = a whole capture).
    image: Option<RgbImage>,
    image_name: String,
    texture: Option<egui::TextureHandle>,
    /// The last capture, kept so another part of it can be chosen.
    capture: Option<RgbImage>,
    /// The part of the shown image dragged over: x, y, width, height in its pixels.
    crop: Option<[i64; 4]>,
    drag_from: Option<egui::Pos2>,
    /// The last image request, and the step it was for.
    token: u64,
    token_step: usize,
    /// The step and action waiting for a click position picked in the game.
    aiming: Option<(usize, usize)>,
    screen_open: bool,
    advanced_open: bool,
    beside_open: bool,
    status: String,
    error: bool,
}

fn number<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    title: &str,
    info: Option<&str>,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    decimals: usize,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        field_label(ui, title);
        if let Some(info) = info {
            help(ui, info);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let speed = if decimals > 0 { 0.1 } else { 1.0 };
            let shown = |v: f64, _| ((v * 10.0).round() / 10.0).to_string();
            let field = egui::DragValue::new(value).range(range).speed(speed).max_decimals(decimals).custom_formatter(shown);
            egui::Frame::new().fill(SURFACE).stroke(egui::Stroke::new(1.0, LINE)).corner_radius(5).show(ui, |ui| ui.add_sized([76.0, 26.0], field));
        });
    });
}

fn choice(ui: &mut egui::Ui, page: &Page, id: &str, title: &str, value: &mut String, options: &[(&str, &str)]) {
    field_label(ui, page.tr(title));
    let current = options.iter().find(|(key, _)| key == value).map(|(_, name)| page.tr(name)).unwrap_or_default();
    combo(id, current, ui.available_width()).show_ui(ui, |ui| {
        for (key, name) in options {
            if ui.selectable_label(value == key, page.tr(name)).clicked() {
                *value = key.to_string();
            }
        }
    });
}

fn swap<T>(items: &mut [T], index: usize, direction: isize) -> usize {
    let other = index as isize + direction;
    if other >= 0 && (other as usize) < items.len() {
        items.swap(index, other as usize);
        other as usize
    } else {
        index
    }
}

/// Move up, move down and delete, for the selected one of `items`. Returns whether it changed.
fn arrange<T>(ui: &mut egui::Ui, page: &Page, items: &mut Vec<T>, selected: &mut usize) -> bool {
    let before = *selected;
    if icon_button(ui, "go-up", &page.tr("Move up"), before > 0).clicked() {
        *selected = swap(items, before, -1);
    }
    if icon_button(ui, "go-down", &page.tr("Move down"), before + 1 < items.len()).clicked() {
        *selected = swap(items, before, 1);
    }
    if icon_button(ui, "user-trash", &page.tr("Delete"), before < items.len()).clicked() {
        items.remove(before);
        *selected = before.min(items.len().saturating_sub(1));
        return true;
    }
    *selected != before
}

/// A new step as a first-time user needs it: wait for an image, then click it.
fn first_step(page: &Page) -> Step {
    Step { name: page.tr("New step"), condition: "image".into(), actions: vec![new_action("found")], ..Step::default() }
}

/// A new action; "found" clicks the image the step waited for.
fn new_action(kind: &str) -> Action {
    match Action::new(kind) {
        Action::Click { x, y, offset, .. } => Action::Click { x, y, detected: kind == "found", offset },
        other => other,
    }
}

/// What still has to be filled in before a draft can be saved: the step, the action and the text.
/// `captured` is the step that shows a capture no part was chosen from yet.
fn problem(draft: &Workflow, captured: Option<usize>) -> Option<(usize, usize, &'static str)> {
    if draft.name.trim().is_empty() {
        return Some((0, 0, "Enter a name."));
    }
    if draft.steps.is_empty() {
        return Some((0, 0, "Add a step first."));
    }
    for (index, step) in draft.steps.iter().enumerate() {
        let image = step.condition == "image";
        if image && step.image.is_empty() {
            let text = if captured == Some(index) {
                "Step {n}: drag over the part to wait for, then select Use this part."
            } else {
                "Step {n}: capture the image to wait for first."
            };
            return Some((index, 0, text));
        }
        for (at, action) in step.actions.iter().enumerate() {
            let text = match action {
                Action::Click { detected: true, .. } if !image => "Step {n}: the found image can be clicked only when the step waits for an image.",
                Action::Key { key } if key_codes(key).is_err() => "Step {n}: check the key name.",
                Action::Macro { macro_id, .. } if macro_id.is_empty() => "Step {n}: choose the macro to run.",
                _ => continue,
            };
            return Some((index, at, text));
        }
    }
    None
}

fn describe_action(page: &Page, action: &Action) -> String {
    match action {
        Action::Click { detected: true, .. } => page.tr("Click the found image"),
        Action::Click { x, y, .. } => fill(&page.tr("Click at {x}, {y}"), &[("x", &x.to_string()), ("y", &y.to_string())]),
        Action::Key { key } => fill(&page.tr("Press {key}"), &[("key", key)]),
        Action::Wait { seconds } => fill(&page.tr("Wait {seconds} s"), &[("seconds", &seconds.to_string())]),
        Action::Macro { macro_id, .. } => match page.m.library.get(macro_id) {
            Some(found) => fill(&page.tr("Run {name}"), &[("name", &found.name)]),
            None => page.tr("Run a macro"),
        },
    }
}

fn describe_step(page: &Page, step: &Step) -> String {
    let when = match step.condition.as_str() {
        "image" if step.image.is_empty() => page.tr("No image yet"),
        "image" => page.tr("When the image appears"),
        "delay" => fill(&page.tr("After {seconds} s"), &[("seconds", &step.delay.to_string())]),
        _ => page.tr("Right away"),
    };
    let what: Vec<String> = step.actions.iter().map(|a| describe_action(page, a)).collect();
    format!("{when} → {}", if what.is_empty() { page.tr("Nothing to do yet") } else { what.join(", ") })
}

impl State {
    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.error = error;
    }

    fn open(&mut self, draft: Option<Workflow>) {
        self.clean = draft.clone();
        self.draft = draft;
        self.ask = None;
        self.from_top = true;
        self.step = 0;
        self.action = 0;
        self.aiming = None;
        self.status.clear();
        self.clear_image();
    }

    pub fn editing(&self) -> bool {
        self.draft.is_some()
    }

    /// Leave the editor for the list; unsaved changes are asked about first.
    pub fn back(&mut self) {
        if self.draft == self.clean {
            self.open(None);
        } else {
            self.ask = Some(Ask::Leave);
        }
    }

    fn clear_image(&mut self) {
        self.image = None;
        self.image_name.clear();
        self.texture = None;
        self.capture = None;
        self.crop = None;
    }

    fn set_image(&mut self, image: RgbImage, name: String) {
        self.image = Some(image);
        self.image_name = name;
        self.texture = None;
        self.crop = None;
    }

    /// Whether the image shown is a whole capture rather than the step's image.
    fn whole(&self) -> bool {
        self.image.is_some() && self.image_name.is_empty()
    }

    fn options(page: &Page) -> Vec<(String, String)> {
        page.m.library.game_options(&page.m.legacy.profiles)
    }

    fn create(&mut self, page: &Page) {
        if page.m.visual.store.is_none() {
            return self.say("Visual workflows are unavailable.", true);
        }
        let options = Self::options(page);
        // The game that is open now, or the first known one.
        let open = page.m.game.as_ref().map(|g| g.1.as_ref().map_or_else(|| Library::game_pattern(&g.0.title), |p| p.title_re.clone()));
        let Some((_, pattern)) = options.iter().find(|(_, p)| Some(p) == open.as_ref()).or(options.first()) else {
            return self.say("Open a game in GFN first. It can then be chosen here.", true);
        };
        let mut draft = new_workflow(pattern);
        draft.name = page.tr("New workflow");
        draft.steps.push(first_step(page));
        self.open(Some(draft));
    }

    fn save(&mut self, page: &mut Page) -> bool {
        let Some(draft) = &self.draft else { return false };
        if let Some((step, action, text)) = problem(draft, self.whole().then_some(self.step)) {
            let text = fill(&page.tr(text), &[("n", &(step + 1).to_string())]);
            if step != self.step {
                self.step = step;
                self.clear_image();
            }
            self.action = action;
            self.say(text, true);
            return false;
        }
        if !Self::options(page).iter().any(|(_, p)| *p == draft.game) {
            self.say("Choose an existing game from the library.", true);
            return false;
        }
        let Some(store) = page.m.visual.store.as_mut() else { return false };
        match store.put(draft.clone()) {
            Ok(saved) => {
                self.clean = Some(saved);
                self.say("Workflow saved.", false);
                true
            }
            Err(error) => {
                self.say(error.to_string(), true);
                false
            }
        }
    }

    fn delete(&mut self, page: &mut Page) {
        let Some(draft) = &self.draft else { return };
        if let Some(store) = page.m.visual.store.as_mut()
            && store.get(&draft.id).is_some()
            && let Err(error) = store.delete(&draft.id)
        {
            self.ask = None;
            return self.say(error.to_string(), true);
        }
        self.open(None);
    }

    /// Take what the controller sent back for this page.
    fn receive(&mut self, page: &mut Page) {
        if let Some((text, error)) = page.m.visual.notice.take() {
            self.say(text, error);
        }
        if let Some((step, action)) = self.aiming
            && let Some((px, py)) = page.m.captured_point.take()
        {
            self.aiming = None;
            let target = self.draft.as_mut().and_then(|d| d.steps.get_mut(step)).and_then(|s| s.actions.get_mut(action));
            if let Some(Action::Click { x, y, detected, offset }) = target {
                (*x, *y, *detected, *offset) = (px as f64, py as f64, false, [0.0, 0.0]);
                self.say("Click position chosen.", false);
            }
        }
        let Some((token, delivered)) = page.m.visual.delivered.take() else { return };
        if token != self.token || self.token_step != self.step {
            return;
        }
        match delivered {
            Delivered::Image(image) => {
                self.capture = Some(image.clone());
                self.set_image(image, String::new());
            }
            Delivered::Imported(name) => {
                if let Some(step) = self.draft.as_mut().and_then(|d| d.steps.get_mut(self.step)) {
                    step.image = name;
                    self.clear_image();
                }
            }
        }
    }

    fn request(&mut self) -> u64 {
        self.token += 1;
        self.token_step = self.step;
        self.token
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        self.receive(page);
        let available = page.m.visual.store.is_some() && page.m.visual.error.is_empty();
        let ctrl = |key| ui.input(|i| i.modifiers.command && i.key_pressed(key));
        let (new, save) = (ctrl(egui::Key::N), ctrl(egui::Key::S));
        if available && new && self.draft.is_none() {
            self.create(page);
        }
        if available && save && self.draft.is_some() && !page.m.visual.busy {
            self.save(page);
        }
        // The state and the buttons stay below the scrolling part; their height is last frame's.
        let id = egui::Id::NULL.with("workflow-footer");
        let footer = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(60.0);
        let height = (ui.available_height() - footer - 8.0).max(80.0);
        let mut area = egui::ScrollArea::vertical().id_salt(self.draft.is_some()).max_height(height).auto_shrink([false, false]);
        if std::mem::take(&mut self.from_top) {
            area = area.vertical_scroll_offset(0.0);
        }
        super::scroll(ui, area, |ui| match self.draft.take() {
            None => self.list(ui, page, available),
            Some(mut draft) => {
                self.form(ui, page, &mut draft);
                self.draft = Some(draft);
            }
        });
        let used = ui.scope(|ui| self.footer(ui, page, available)).response.rect.height();
        if (used - footer).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, used));
            ui.ctx().request_repaint();
        }
    }

    // ----- the list -----

    fn list(&mut self, ui: &mut egui::Ui, page: &mut Page, available: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            muted(ui, page.tr("Acts when a chosen image appears on the game screen."));
            help(ui, &page.tr(VISUAL_INFO));
        });
        let workflows: Vec<Workflow> = page.m.visual.store.as_ref().map(|s| s.workflows().to_vec()).unwrap_or_default();
        if workflows.is_empty() && available {
            ui.add_space(4.0);
            for line in [
                "1. Capture what to wait for, such as a button in the game.",
                "2. Choose what to do when it appears.",
                "3. Save it and start it while the game is open.",
            ] {
                ui.add(egui::Label::new(RichText::new(page.tr(line)).color(TEXT).size(13.0)).wrap());
            }
            ui.add_space(4.0);
        }
        let games = Self::options(page);
        let mut opened = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for workflow in &workflows {
                let count = workflow.steps.len();
                let steps = fill(&page.tr(if count == 1 { "{count} step" } else { "{count} steps" }), &[("count", &count.to_string())]);
                let game = games.iter().find(|(_, p)| *p == workflow.game).map(|(n, _)| format!("{n} · ")).unwrap_or_default();
                let automatic = if workflow.automatic { format!(" · {}", page.tr("starts by itself")) } else { String::new() };
                if super::row(ui, false, &workflow.name, &format!("{game}{steps}{automatic}"), TEXT).clicked() {
                    opened = Some(workflow.clone());
                }
            }
        });
        ui.add_space(4.0);
        if ui.add_enabled(available, primary(page.tr("New workflow"))).clicked() {
            self.create(page);
        } else if opened.is_some() {
            self.open(opened);
        }
    }

    // ----- below the page: the state, questions and the main buttons -----

    fn footer(&mut self, ui: &mut egui::Ui, page: &mut Page, available: bool) {
        let (active, paused) = (page.m.visual.active, page.m.visual.active && page.m.visual.paused);
        if let Some(ask) = self.ask.filter(|_| self.draft.is_some()) {
            super::rule(ui);
            ui.label(page.tr(if ask == Ask::Delete { "Delete this workflow? This cannot be undone." } else { "Save your changes?" }));
            ui.horizontal_wrapped(|ui| {
                if ask == Ask::Delete {
                    if ui.add(egui::Button::new(page.tr("Delete")).with_class(DANGER_CLASS)).clicked() {
                        self.delete(page);
                    }
                } else {
                    if ui.add(primary(page.tr("Save"))).clicked() {
                        self.ask = None;
                        if self.save(page) {
                            self.open(None);
                        }
                    }
                    if ui.button(page.tr("Discard")).clicked() {
                        self.open(None);
                    }
                }
                if ui.button(page.tr("Cancel")).clicked() {
                    self.ask = None;
                }
            });
            return;
        }
        let (status, failed) = self.status_line(page);
        if !status.is_empty() {
            ui.add(egui::Label::new(RichText::new(status).color(if failed { DANGER } else { MUTED }).size(12.0)).wrap());
        }
        ui.horizontal_wrapped(|ui| {
            if active {
                if paused {
                    if ui.add(primary(page.tr("Resume"))).clicked() {
                        self.status.clear();
                        page.cmd(Command::VisualResume);
                    }
                } else if ui.button(page.tr("Pause")).clicked() {
                    page.cmd(Command::VisualPause);
                }
                if ui.button(page.tr("Stop workflow")).clicked() {
                    self.status.clear();
                    page.cmd(Command::VisualStop);
                }
            }
            if self.draft.is_none() {
                return;
            }
            let editable = available && !page.m.visual.busy;
            if !active
                && ui
                    .add_enabled(editable, primary(page.tr("Save and start")))
                    .on_hover_text(page.tr("The game must be open. F9 pauses it."))
                    .clicked()
                && self.save(page)
                && let Some(id) = self.draft.as_ref().map(|d| d.id.clone())
            {
                self.status.clear();
                page.cmd(Command::VisualStart(id));
            }
            if ui.add_enabled(editable && self.draft != self.clean, egui::Button::new(page.tr("Save"))).clicked() {
                self.save(page);
            }
        });
    }

    /// The editor message, or the running workflow's state · step · message, and whether it is
    /// an error.
    fn status_line(&self, page: &Page) -> (String, bool) {
        if !self.status.is_empty() {
            return (page.tr(&self.status), self.error);
        }
        let v = &page.m.visual;
        if !v.error.is_empty() {
            return (page.tr(&v.error), true);
        }
        if v.state == "idle" || v.state.is_empty() {
            return (String::new(), false);
        }
        if v.active && (v.state == "paused" || v.state == "running") {
            return (page.tr(&v.message), false);
        }
        let mut parts = vec![page.tr(&v.state)];
        if ["waiting", "waiting-macro", "executing", "completed-step", "skipped"].contains(&v.state.as_str()) {
            parts.push(fill(&page.tr("Step {n}"), &[("n", &(v.step + 1).to_string())]));
        }
        // An executing step reports only the action's internal name.
        if !v.message.is_empty() && v.state != "executing" && v.state != "cancelled" {
            parts.push(page.tr(&v.message));
        }
        (parts.join(" · "), v.state == "failed")
    }

    // ----- the editor -----

    fn form(&mut self, ui: &mut egui::Ui, page: &mut Page, d: &mut Workflow) {
        field_label(ui, page.tr("Name"));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(ui.available_width() - 84.0));
            if icon_button(ui, "edit-copy", &page.tr("Duplicate"), true).clicked() {
                d.id = uuid_text();
                d.name = fill(&page.tr("{name} copy"), &[("name", &d.name)]);
                d.automatic = false;
                self.clean = None;
                self.say("This is a copy. Save it to keep it.", false);
            }
            if icon_button(ui, "user-trash", &page.tr("Delete"), true).clicked() {
                self.ask = Some(Ask::Delete);
            }
        });
        let options = Self::options(page);
        field_label(ui, page.tr("Game"));
        let game = options.iter().find(|(_, p)| *p == d.game).map(|(n, _)| n.clone()).unwrap_or_else(|| page.tr("Choose…"));
        combo("workflow-game", game, ui.available_width()).show_ui(ui, |ui| {
            for (name, pattern) in &options {
                if ui.selectable_label(d.game == *pattern, name).clicked() {
                    d.game = pattern.clone();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            check(ui, &mut d.automatic, page.tr("Start by itself when this game opens"));
            help(ui, &page.tr(AUTOMATIC_INFO));
        });

        bar_section(ui, &page.tr("Steps · from top to bottom"), None);
        self.step = self.step.min(d.steps.len().saturating_sub(1));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, s) in d.steps.iter().enumerate() {
                let row = super::row(ui, i == self.step, &format!("{}. {}", i + 1, s.name), &describe_step(page, s), TEXT);
                if row.clicked() && i != self.step {
                    self.step = i;
                    self.action = 0;
                    self.clear_image();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ui.add(labeled(ui.ctx(), "list-add", page.tr("Add step"))).clicked() {
                d.steps.push(first_step(page));
                self.step = d.steps.len() - 1;
                self.action = 0;
                self.clear_image();
            }
            if !d.steps.is_empty() && arrange(ui, page, &mut d.steps, &mut self.step) {
                self.action = 0;
                self.clear_image();
            }
        });
        let (reference, game, workflow) = ((d.ref_width, d.ref_height), d.game.clone(), d.clone());
        if let Some(step) = d.steps.get_mut(self.step) {
            self.step_form(ui, page, step, reference, &game, &workflow);
        }

        ui.add_space(8.0);
        super::rule(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            expander(ui, &mut self.screen_open, &page.tr("Game screen size"));
            help(ui, &page.tr(REFERENCE_INFO));
        });
        if self.screen_open {
            number(ui, &page.tr("Width"), None, &mut d.ref_width, 1..=10000, 0);
            number(ui, &page.tr("Height"), None, &mut d.ref_height, 1..=10000, 0);
        }
    }

    fn step_form(&mut self, ui: &mut egui::Ui, page: &mut Page, step: &mut Step, reference: (i64, i64), game: &str, workflow: &Workflow) {
        ui.add_space(8.0);
        super::rule(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            section(ui, fill(&page.tr("Step {n}"), &[("n", &(self.step + 1).to_string())]));
            ui.add(egui::TextEdit::singleline(&mut step.name).hint_text(page.tr("Step name")).desired_width(f32::INFINITY));
        });
        let conditions = [("image", "When an image appears"), ("delay", "After some time"), ("always", "Right away")];
        choice(ui, page, "condition", "When to act", &mut step.condition, &conditions);
        match step.condition.as_str() {
            "image" => self.image_form(ui, page, step, reference, game, workflow),
            "delay" => number(ui, &page.tr("Seconds to wait"), None, &mut step.delay, 0.0..=600.0, 1),
            _ => {}
        }

        ui.add_space(6.0);
        section(ui, page.tr("What to do · in order"));
        self.action = self.action.min(step.actions.len().saturating_sub(1));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, action) in step.actions.iter().enumerate() {
                if super::row(ui, i == self.action, &format!("{}. {}", i + 1, describe_action(page, action)), "", TEXT).clicked() {
                    self.action = i;
                }
            }
        });
        let waits = step.condition == "image";
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let button = labeled(ui.ctx(), "list-add", page.tr("Add action"));
            egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                ui.set_min_width(170.0);
                for (kind, name) in [
                    ("found", "Click the found image"),
                    ("click", "Click a position"),
                    ("key", "Press a key"),
                    ("wait", "Wait"),
                    ("macro", "Run a macro"),
                ] {
                    if (kind != "found" || waits) && ui.button(page.tr(name)).clicked() {
                        step.actions.push(new_action(kind));
                        self.action = step.actions.len() - 1;
                        ui.close();
                    }
                }
            });
            if !step.actions.is_empty() {
                arrange(ui, page, &mut step.actions, &mut self.action);
            }
        });
        if let Some(action) = step.actions.get_mut(self.action) {
            self.action_form(ui, page, action, waits, reference, game);
        }
    }

    /// The image a step waits for: capture it, drag over the part that matters, try it.
    fn image_form(&mut self, ui: &mut egui::Ui, page: &mut Page, step: &mut Step, reference: (i64, i64), game: &str, workflow: &Workflow) {
        if self.image.is_none() && !step.image.is_empty() && self.image_name != step.image {
            let loaded = page.m.visual.store.as_ref().map(|s| s.load_image(&step.image));
            match loaded {
                Some(Ok(image)) => self.set_image(image, step.image.clone()),
                Some(Err(error)) => {
                    self.image_name = step.image.clone();
                    self.say(error.to_string(), true);
                }
                None => {}
            }
        }
        if !self.whole() {
            field_label(ui, page.tr("Image to wait for"));
        }
        let guide = if self.whole() {
            "Drag over the part to wait for. Drag a little wider first: the part is then shown larger, and you can drag again to trim it."
        } else if self.image.is_some() {
            "The step waits for this image. Drag over the part to keep to trim it: a moving background makes it harder to find."
        } else {
            "Select Capture the game while the button to wait for is on the game screen. The picture is taken after 3 seconds."
        };
        muted(ui, page.tr(guide));
        self.picture(ui);
        if self.whole() || self.crop.is_some() || (self.image.is_some() && self.capture.is_some()) {
            ui.horizontal_wrapped(|ui| {
                let cropping = self.whole() || self.crop.is_some();
                if cropping && ui.add_enabled(self.crop.is_some(), primary(page.tr("Use this part"))).clicked() {
                    self.apply_crop(page, step);
                } else if self.whole() && !step.image.is_empty() && ui.button(page.tr("Keep the previous image")).clicked() {
                    self.clear_image();
                } else if !self.whole()
                    && self.capture.is_some()
                    && ui.button(page.tr("Choose again from the capture")).clicked()
                    && let Some(capture) = self.capture.clone()
                {
                    self.set_image(capture, String::new());
                }
            });
        }
        let busy = page.m.visual.busy;
        ui.horizontal_wrapped(|ui| {
            let text = page.tr("Capture the game");
            let button = if self.image.is_none() { primary(text) } else { egui::Button::new(text) };
            let tip = "This window hides and the game screen is captured after 3 seconds. Keep the game in front. No input is sent.";
            if ui.add_enabled(!busy, button).on_hover_text(page.tr(tip)).clicked() {
                let token = self.request();
                page.cmd(Command::VisualCapture { token, pattern: game.to_string(), width: reference.0, height: reference.1 });
            }
            let tip = "Use an image cut from a screenshot of the same size as the game screen.";
            if ui.add_enabled(!busy, egui::Button::new(page.tr("Open an image…"))).on_hover_text(page.tr(tip)).clicked() {
                let token = self.request();
                page.cmd(Command::VisualImport(token));
            }
            let tip = "This window hides and looks for the image in the game after 3 seconds. No input is sent.";
            let ready = !busy && !step.image.is_empty();
            if ui.add_enabled(ready, egui::Button::new(page.tr("Try finding it"))).on_hover_text(page.tr(tip)).clicked() {
                page.cmd(Command::VisualTest { workflow: Box::new(workflow.clone()), step: Box::new(step.clone()) });
            }
        });
        number(ui, &page.tr("Wait up to · seconds (0 = no limit)"), None, &mut step.timeout, 0.0..=86400.0, 1);
        if step.timeout > 0.0 {
            let options = [("stop", "Stop the workflow"), ("skip", "Go on to the next step")];
            choice(ui, page, "failure", "If it does not appear", &mut step.failure, &options);
        }
        expander(ui, &mut self.advanced_open, &page.tr("Advanced settings"));
        if !self.advanced_open {
            return;
        }
        let shown = (step.threshold * 1000.0).round() / 10.0;
        let mut percent = shown;
        number(ui, &page.tr("Similarity needed · %"), Some(&page.tr(SIMILAR_INFO)), &mut percent, 1.0..=100.0, 1);
        if percent != shown {
            step.threshold = percent / 100.0;
        }
        number(ui, &page.tr("Times found in a row"), Some(&page.tr(CONFIRM_INFO)), &mut step.confirm, 1..=100, 0);
        let mut limited = step.region.is_some();
        if check(ui, &mut limited, page.tr("Search only part of the screen")).changed() {
            step.region = limited.then_some([0, 0, reference.0, reference.1]);
        }
        let dragged = self.crop.filter(|_| self.whole());
        if let Some(region) = &mut step.region {
            muted(ui, page.tr("Capture the game, drag over the part to search, then select this button. Or enter the pixels."));
            if ui.add_enabled(dragged.is_some(), egui::Button::new(page.tr("Search in the dragged part"))).clicked()
                && let Some(part) = dragged
            {
                *region = part;
                self.crop = None;
            }
            let limits = [0..=10000, 0..=10000, 1..=10000, 1..=10000];
            for ((value, name), limit) in region.iter_mut().zip(["From the left", "From the top", "Width", "Height"]).zip(limits) {
                number(ui, &page.tr(name), None, value, limit, 0);
            }
        }
    }

    /// The image, as large as it fits; dragging over it selects a part.
    fn picture(&mut self, ui: &mut egui::Ui) {
        let tallest = if self.whole() { 240.0 } else { 120.0 };
        let Some(image) = &self.image else { return };
        let texture = self.texture.get_or_insert_with(|| {
            let size = [image.width() as usize, image.height() as usize];
            ui.ctx().load_texture("workflow-image", egui::ColorImage::from_rgb(size, image.as_raw()), egui::TextureOptions::LINEAR)
        });
        let (w, h) = (image.width() as f32, image.height() as f32);
        let scale = (ui.available_width() / w).min(tallest / h).min(4.0);
        let picture = egui::Image::new((texture.id(), egui::vec2(w * scale, h * scale))).sense(egui::Sense::click_and_drag());
        let response = ui.add(picture).on_hover_cursor(egui::CursorIcon::Crosshair);
        let rect = response.rect;
        if response.drag_started() {
            self.drag_from = ui.input(|i| i.pointer.press_origin());
        }
        if response.dragged()
            && let (Some(from), Some(to)) = (self.drag_from, response.interact_pointer_pos())
        {
            self.crop = selection(from - rect.min, to - rect.min, scale, (image.width(), image.height()));
        } else if response.clicked() {
            self.crop = None;
        }
        if let Some([x, y, cw, ch]) = self.crop {
            let at = |x: i64, y: i64| rect.min + egui::vec2(x as f32, y as f32) * scale;
            let part = egui::Rect::from_min_max(at(x, y), at(x + cw, y + ch));
            let shade = egui::Color32::from_black_alpha(150);
            let painter = ui.painter();
            for outside in [
                rect.with_max_y(part.top()),
                rect.with_min_y(part.bottom()),
                egui::Rect::from_min_max(egui::pos2(rect.left(), part.top()), part.left_bottom()),
                egui::Rect::from_min_max(part.right_top(), egui::pos2(rect.right(), part.bottom())),
            ] {
                painter.rect_filled(outside, 0, shade);
            }
            painter.rect_stroke(part, 0, egui::Stroke::new(1.5, ACCENT), egui::StrokeKind::Outside);
        }
    }

    fn apply_crop(&mut self, page: &mut Page, step: &mut Step) {
        let (Some(image), Some([x, y, w, h])) = (&self.image, self.crop) else { return };
        let cropped = gfn_core::image::imageops::crop_imm(image, x as u32, y as u32, w as u32, h as u32).to_image();
        let saved = match page.m.visual.store.as_ref() {
            Some(store) => store.save_image(&cropped),
            None => return self.say("Visual workflows are unavailable.", true),
        };
        match saved {
            Ok(name) => {
                step.image = name.clone();
                self.set_image(cropped, name);
                self.say("Image ready. Try finding it while it is on the game screen.", false);
            }
            Err(error) => self.say(error.to_string(), true),
        }
    }

    fn action_form(&mut self, ui: &mut egui::Ui, page: &mut Page, action: &mut Action, waits: bool, reference: (i64, i64), game: &str) {
        match action {
            Action::Click { x, y, detected, offset } => {
                if waits || *detected {
                    let mut at = if *detected { "found" } else { "position" }.to_string();
                    choice(ui, page, "click-at", "Where to click", &mut at, &[("found", "The found image"), ("position", "A fixed position")]);
                    if (at == "found") != *detected {
                        *detected = at == "found";
                        *offset = [0.0, 0.0];
                    }
                }
                if *detected && !waits {
                    let text = page.tr("This step does not wait for an image. Choose a fixed position.");
                    ui.add(egui::Label::new(RichText::new(text).color(DANGER).size(12.0)).wrap());
                }
                if !*detected {
                    if ui.button(page.tr("Choose the position in the game")).clicked() {
                        self.aiming = Some((self.step, self.action));
                        self.status.clear();
                        page.cmd(Command::CapturePoint(RecordRequest {
                            pattern: game.to_string(),
                            width: reference.0,
                            height: reference.1,
                            keyboard: false,
                            mouse: false,
                            replace: false,
                            capacity: 0,
                            prefix: Vec::new(),
                            prefix_limit: 0,
                        }));
                    }
                    muted(ui, page.tr("This window hides. Point at the place in the game and press F9. Nothing is clicked."));
                    number(ui, &page.tr("From the left"), None, x, 0.0..=10000.0, 0);
                    number(ui, &page.tr("From the top"), None, y, 0.0..=10000.0, 0);
                }
                if *detected || *offset != [0.0, 0.0] {
                    expander(ui, &mut self.beside_open, &page.tr("Click beside the center"));
                    if self.beside_open {
                        number(ui, &page.tr("Pixels to the right (minus = left)"), None, &mut offset[0], -10000.0..=10000.0, 0);
                        number(ui, &page.tr("Pixels down (minus = up)"), None, &mut offset[1], -10000.0..=10000.0, 0);
                    }
                }
            }
            Action::Key { key } => {
                field_label(ui, page.tr("Key · such as Enter, Esc, Space or Ctrl+A"));
                ui.add(egui::TextEdit::singleline(key).desired_width(f32::INFINITY));
                if let Err(error) = key_codes(key) {
                    ui.add(egui::Label::new(RichText::new(page.tr(&error.to_string())).color(DANGER).size(12.0)).wrap());
                }
            }
            Action::Wait { seconds } => number(ui, &page.tr("Seconds to wait"), None, seconds, 0.0..=600.0, 1),
            Action::Macro { macro_id, full } => {
                let macros: Vec<(String, String, bool)> = page
                    .m
                    .library
                    .macros()
                    .iter()
                    .filter(|m| m.title_re == game && (m.kind == "login" || m.kind == "normal") && !m.hidden && m.enabled)
                    .map(|m| {
                        let login = m.kind == "login";
                        (m.id.clone(), format!("{} · {}", m.name, page.tr(if login { "Login macro" } else { "Normal macro" })), login)
                    })
                    .collect();
                if macros.is_empty() {
                    muted(ui, page.tr("This game has no macros yet. Make one in the Library tab first."));
                    return;
                }
                field_label(ui, page.tr("Macro to run"));
                let chosen = macros.iter().find(|(id, ..)| id == macro_id);
                let login = chosen.is_some_and(|c| c.2);
                let current = chosen.map(|c| c.1.clone()).unwrap_or_else(|| page.tr("Choose…"));
                combo("workflow-macro", current, ui.available_width()).show_ui(ui, |ui| {
                    for (id, name, login) in &macros {
                        if ui.selectable_label(macro_id == id, name).clicked() {
                            *macro_id = id.clone();
                            *full &= *login;
                        }
                    }
                });
                if login {
                    check(ui, full, page.tr("Full login"));
                }
            }
        }
    }
}

/// The pixels between two points dragged on an image shown at `scale`; None for an empty part.
fn selection(a: egui::Vec2, b: egui::Vec2, scale: f32, size: (u32, u32)) -> Option<[i64; 4]> {
    let pixel = |v: f32, limit: u32| (v / scale).clamp(0.0, limit as f32);
    let (x0, x1) = (pixel(a.x.min(b.x), size.0).floor() as i64, pixel(a.x.max(b.x), size.0).ceil() as i64);
    let (y0, y1) = (pixel(a.y.min(b.y), size.1).floor() as i64, pixel(a.y.max(b.y), size.1).ceil() as i64);
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

fn uuid_text() -> String {
    // Python's duplicate uses str(uuid4()): hyphenated.
    let id = new_id();
    format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(step: Step) -> Workflow {
        Workflow { steps: vec![Step { condition: "always".into(), ..Step::default() }, step], ..new_workflow("x") }
    }

    #[test]
    fn says_what_is_missing_and_where() {
        assert_eq!(problem(&new_workflow("x"), None).unwrap().2, "Add a step first.");
        let mut waiting = draft(Step { condition: "image".into(), actions: vec![new_action("wait"), new_action("macro")], ..Step::default() });
        assert_eq!(problem(&waiting, None), Some((1, 0, "Step {n}: capture the image to wait for first.")));
        assert!(problem(&waiting, Some(1)).unwrap().2.contains("drag over"));
        waiting.steps[1].image = "a.png".into();
        assert_eq!(problem(&waiting, None), Some((1, 1, "Step {n}: choose the macro to run.")));
        waiting.steps[1].actions = vec![new_action("found"), new_action("click"), new_action("key")];
        assert_eq!(problem(&waiting, None), None);
        assert!(gfn_core::workflows::validate(&waiting).is_ok());
        waiting.steps[1].condition = "delay".into();
        assert_eq!(problem(&waiting, None).map(|p| (p.0, p.1)), Some((1, 0)));
    }

    #[test]
    fn dragging_selects_whole_pixels_inside_the_image() {
        let v = egui::vec2;
        assert_eq!(selection(v(30.0, 20.0), v(10.0, 10.0), 0.5, (100, 100)), Some([20, 20, 40, 20]));
        assert_eq!(selection(v(-5.0, 1.1), v(500.0, 2.1), 1.0, (100, 50)), Some([0, 1, 100, 2]));
        assert_eq!(selection(v(5.0, 5.0), v(5.0, 5.0), 1.0, (100, 100)), None);
    }
}
