//! Macro Studio's Visual Workflows tab, as the Python app's ui_visual_workflows.py: edit a
//! draft, then Save; Start runs it in the matching game. Capture and recognition tests hide the
//! popup for 3 seconds and never send input.

use eframe::egui::{self, RichText};
use gfn_core::image::RgbImage;
use gfn_core::keys::key_codes;
use gfn_core::library::new_id;
use gfn_core::workflows::{Action, Step, Workflow, new_workflow};

use super::{DANGER, MUTED, Page, combo, field_label, help, icon, muted, primary, section};
use crate::controller::Command;
use crate::model::Delivered;

const VISUAL_INFO: &str = "A workflow watches the game screen for an image you capture, such as a button. When it appears, a step can click it, press a key or run one of your macros; otherwise it waits or skips after a timeout. Use it for things that appear at unpredictable times. Save the workflow, then Start it while the game is open.";

pub struct State {
    selected: Option<String>,
    draft: Option<Workflow>,
    step: usize,
    action: usize,
    add_kind: &'static str,
    /// The template or capture shown for cropping, and the file it came from ("" = capture).
    image: Option<RgbImage>,
    image_name: String,
    texture: Option<egui::TextureHandle>,
    crop: [i64; 4],
    /// The last image request, and the step it was for.
    token: u64,
    token_step: usize,
    status: String,
    error: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            selected: None,
            draft: None,
            step: 0,
            action: 0,
            add_kind: "click",
            image: None,
            image_name: String::new(),
            texture: None,
            crop: [0, 0, 100, 100],
            token: 0,
            token_step: 0,
            status: String::new(),
            error: false,
        }
    }
}

fn real(ui: &mut egui::Ui, title: &str, value: &mut f64, low: f64, high: f64, step: f64) {
    ui.horizontal(|ui| {
        field_label(ui, title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let decimals = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 2 };
            ui.add(egui::DragValue::new(value).range(low..=high).speed(step).fixed_decimals(decimals));
        });
    });
}

fn int(ui: &mut egui::Ui, title: &str, value: &mut i64, low: i64, high: i64) {
    ui.horizontal(|ui| {
        field_label(ui, title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::DragValue::new(value).range(low..=high));
        });
    });
}

fn choice(ui: &mut egui::Ui, page: &Page, id: &str, title: &str, value: &mut String, options: &[(&str, &str)]) {
    field_label(ui, title);
    let current = options.iter().find(|(key, _)| key == value).map(|(_, name)| page.tr(name)).unwrap_or_default();
    combo(id, current, ui.available_width()).show_ui(ui, |ui| {
        for (key, name) in options {
            if ui.selectable_label(value == key, page.tr(name)).clicked() {
                *value = key.to_string();
            }
        }
    });
}

/// Four numbers in two columns: x, y, width, height.
fn rectangle(ui: &mut egui::Ui, page: &Page, title: &str, values: &mut [i64; 4]) {
    section(ui, title);
    egui::Grid::new(title).num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
        for (index, name) in ["X", "Y", "Width", "Height"].iter().enumerate() {
            field_label(ui, page.tr(name));
            ui.add(egui::DragValue::new(&mut values[index]).range(if index < 2 { 0 } else { 1 }..=10000));
            if index % 2 == 1 {
                ui.end_row();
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

impl State {
    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.error = error;
    }

    fn select(&mut self, page: &Page, id: Option<String>) {
        self.draft = id.as_deref().and_then(|id| page.m.visual.store.as_ref()?.get(id).cloned());
        self.selected = id;
        self.step = 0;
        self.action = 0;
        self.clear_image();
    }

    fn clear_image(&mut self) {
        self.image = None;
        self.image_name.clear();
        self.texture = None;
    }

    fn set_image(&mut self, image: RgbImage, name: String) {
        self.crop = [0, 0, i64::from(image.width()), i64::from(image.height())];
        self.image = Some(image);
        self.image_name = name;
        self.texture = None;
    }

    fn options(page: &Page) -> Vec<(String, String)> {
        page.m.library.game_options(&page.m.legacy.profiles)
    }

    fn create(&mut self, page: &Page) {
        if page.m.visual.store.is_none() {
            return self.say("Visual workflows are unavailable.", true);
        }
        let Some((_, pattern)) = Self::options(page).into_iter().next() else {
            return self.say("Add a game in the macro library first.", true);
        };
        self.draft = Some(new_workflow(&pattern));
        self.selected = None;
        self.step = 0;
        self.action = 0;
        self.clear_image();
    }

    fn save(&mut self, page: &mut Page) -> bool {
        let Some(draft) = &self.draft else { return false };
        if !Self::options(page).iter().any(|(_, p)| *p == draft.game) {
            self.say("Choose an existing game from the library.", true);
            return false;
        }
        let Some(store) = page.m.visual.store.as_mut() else { return false };
        match store.put(draft.clone()) {
            Ok(saved) => {
                self.selected = Some(saved.id);
                self.say("Workflow saved.", false);
                true
            }
            Err(error) => {
                self.say(error.to_string(), true);
                false
            }
        }
    }

    /// Take what the controller sent back for this page.
    fn receive(&mut self, page: &mut Page) {
        if let Some((text, error)) = page.m.visual.notice.take() {
            self.say(text, error);
        }
        let Some((token, delivered)) = page.m.visual.delivered.take() else { return };
        if token != self.token || self.token_step != self.step {
            return;
        }
        match delivered {
            Delivered::Image(image) => self.set_image(image, String::new()),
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
        let error = page.m.visual.error.clone();
        let available = page.m.visual.store.is_some() && error.is_empty();
        let editable = available && self.draft.is_some() && !page.m.visual.busy;
        let (active, paused) = (page.m.visual.active, page.m.visual.active && page.m.visual.paused);
        let ctrl = |key| ui.input(|i| i.modifiers.command && i.key_pressed(key));
        if available && ctrl(egui::Key::N) {
            self.create(page);
        }
        if editable && ctrl(egui::Key::S) {
            self.save(page);
        }
        ui.horizontal(|ui| {
            muted(ui, page.tr("Acts when a chosen image appears on the game screen."));
            help(ui, &page.tr(VISUAL_INFO));
        });
        let workflows: Vec<(String, String)> =
            page.m.visual.store.as_ref().map(|s| s.workflows().iter().map(|w| (w.id.clone(), w.name.clone())).collect()).unwrap_or_default();
        let current = self
            .selected
            .as_ref()
            .and_then(|id| workflows.iter().find(|(i, _)| i == id))
            .map(|(_, n)| n.clone())
            .or_else(|| self.draft.as_ref().map(|d| d.name.clone()))
            .unwrap_or_else(|| page.tr("Choose…"));
        ui.add_enabled_ui(!workflows.is_empty(), |ui| {
            combo("workflow", current, ui.available_width()).show_ui(ui, |ui| {
                    for (id, name) in &workflows {
                        if ui.selectable_label(self.selected.as_ref() == Some(id), name).clicked() {
                            self.select(page, Some(id.clone()));
                        }
                    }
                });
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(available, egui::Button::new(page.tr("New workflow"))).clicked() {
                self.create(page);
            }
            if ui.add_enabled(editable, egui::Button::image(icon(ui.ctx(), "edit-copy"))).on_hover_text(page.tr("Duplicate")).clicked()
                && let Some(draft) = &mut self.draft {
                    draft.id = uuid_text();
                    draft.name = format!("{} copy", draft.name);
                    draft.automatic = false;
                    self.selected = None;
                }
            if ui.add_enabled(editable, egui::Button::image(icon(ui.ctx(), "user-trash"))).on_hover_text(page.tr("Delete")).clicked()
                && let Some(draft) = self.draft.take() {
                    if let Some(store) = page.m.visual.store.as_mut()
                        && store.get(&draft.id).is_some()
                        && let Err(error) = store.delete(&draft.id) {
                            self.say(error.to_string(), true);
                        }
                    self.selected = None;
                    self.clear_image();
                }
        });
        let bottom = 78.0;
        super::scroll(ui, egui::ScrollArea::vertical().max_height((ui.available_height() - bottom).max(80.0)).auto_shrink([false, false]), |ui| {
            match self.draft.take() {
                None => {
                    if error.is_empty() {
                        muted(ui, page.tr("Choose a workflow or create a new one."));
                    } else {
                        ui.label(RichText::new(page.tr(&error)).color(DANGER).size(12.0));
                    }
                }
                Some(mut draft) => {
                    self.form(ui, page, &mut draft);
                    self.draft = Some(draft);
                }
            }
        });
        let status = self.status_line(page);
        if !status.is_empty() {
            let color = if self.error || !error.is_empty() { DANGER } else { MUTED };
            ui.add(egui::Label::new(RichText::new(status).color(color).size(12.0)).wrap());
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(editable, primary(page.tr("Save"))).clicked() {
                self.save(page);
            }
            if ui.add_enabled(editable && !active, egui::Button::new(page.tr("Start"))).clicked() && self.save(page)
                && let Some(id) = self.selected.clone() {
                    page.cmd(Command::VisualStart(id));
                }
            if ui.add_enabled(active && !paused, egui::Button::new(page.tr("Pause"))).clicked() {
                page.cmd(Command::VisualPause);
            }
            if ui.add_enabled(paused, egui::Button::new(page.tr("Resume"))).clicked() {
                page.cmd(Command::VisualResume);
            }
            if ui.add_enabled(active, egui::Button::image(icon(ui.ctx(), "media-playback-stop"))).on_hover_text(page.tr("Stop")).clicked() {
                page.cmd(Command::VisualStop);
            }
        });
    }

    /// The editor message, or the running workflow's state · step · message.
    fn status_line(&self, page: &Page) -> String {
        if !self.status.is_empty() {
            return page.tr(&self.status);
        }
        let v = &page.m.visual;
        if !v.error.is_empty() {
            return page.tr(&v.error);
        }
        if v.state == "idle" || v.state.is_empty() {
            return String::new();
        }
        let mut parts = vec![page.tr(&v.state)];
        if ["running", "paused", "waiting", "waiting-macro", "executing", "completed-step", "skipped"].contains(&v.state.as_str()) {
            parts.push(format!("{} {}", page.tr("Step"), v.step + 1));
        }
        if !v.message.is_empty() {
            parts.push(page.tr(&v.message));
        }
        parts.join(" · ")
    }

    fn form(&mut self, ui: &mut egui::Ui, page: &mut Page, d: &mut Workflow) {
        section(ui, page.tr("Workflow settings"));
        field_label(ui, page.tr("Name"));
        ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
        let options = Self::options(page);
        field_label(ui, page.tr("Game"));
        let game = options.iter().find(|(_, p)| *p == d.game).map(|(n, _)| n.clone()).unwrap_or_default();
        combo("workflow-game", game, ui.available_width()).show_ui(ui, |ui| {
            for (name, pattern) in &options {
                if ui.selectable_label(d.game == *pattern, name).clicked() {
                    d.game = pattern.clone();
                }
            }
        });
        ui.checkbox(&mut d.automatic, page.tr("Run automatically for this game"));
        muted(ui, page.tr("Saving automatic replaces the automatic workflow for this game. Changes are drafts until Save."));
        muted(ui, page.tr("Opening this panel pauses a running workflow. Resume hides the panel and continues only after checking the game. Stop ends the workflow."));
        int(ui, &page.tr("Reference width"), &mut d.ref_width, 1, 10000);
        int(ui, &page.tr("Reference height"), &mut d.ref_height, 1, 10000);

        section(ui, page.tr("Steps"));
        self.step = self.step.min(d.steps.len().saturating_sub(1));
        let label = |i: usize, s: &Step| format!("{}. {}", i + 1, s.name);
        let selected = d.steps.get(self.step).map(|s| label(self.step, s)).unwrap_or_default();
        let mut picked = None;
        combo("workflow-step", selected, ui.available_width()).show_ui(ui, |ui| {
            for (i, s) in d.steps.iter().enumerate() {
                if ui.selectable_label(i == self.step, label(i, s)).clicked() {
                    picked = Some(i);
                }
            }
        });
        if let Some(i) = picked.filter(|i| *i != self.step) {
            self.step = i;
            self.action = 0;
            self.clear_image();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(page.tr("Add step")).clicked() {
                d.steps.push(Step::default());
                self.step = d.steps.len() - 1;
                self.action = 0;
                self.clear_image();
            }
            if ui.button(page.tr("Remove step")).clicked() && self.step < d.steps.len() {
                d.steps.remove(self.step);
                self.clear_image();
            }
            if ui.button(page.tr("Step up")).clicked() {
                self.step = swap(&mut d.steps, self.step, -1);
            }
            if ui.button(page.tr("Step down")).clicked() {
                self.step = swap(&mut d.steps, self.step, 1);
            }
        });
        let (ref_width, ref_height, game) = (d.ref_width, d.ref_height, d.game.clone());
        let workflow = d.clone();
        if let Some(step) = d.steps.get_mut(self.step) {
            self.step_form(ui, page, step, (ref_width, ref_height), &game, &workflow);
        }
    }

    fn step_form(&mut self, ui: &mut egui::Ui, page: &mut Page, step: &mut Step, reference: (i64, i64), game: &str, workflow: &Workflow) {
        field_label(ui, page.tr("Step name"));
        ui.add(egui::TextEdit::singleline(&mut step.name).desired_width(f32::INFINITY));
        choice(ui, page, "condition", &page.tr("Condition"), &mut step.condition, &[("always", "Always"), ("image", "Wait for image"), ("delay", "Delay")]);
        real(ui, &page.tr("Delay · seconds"), &mut step.delay, 0.0, 600.0, 0.1);
        real(ui, &page.tr("Confidence · 0–1"), &mut step.threshold, 0.01, 1.0, 0.01);
        int(ui, &page.tr("Stable matches"), &mut step.confirm, 1, 100);
        real(ui, &page.tr("Timeout · seconds (0 = unlimited)"), &mut step.timeout, 0.0, 86400.0, 0.1);
        choice(ui, page, "failure", &page.tr("On timeout"), &mut step.failure, &[("stop", "Stop workflow"), ("skip", "Skip step")]);
        let mut limited = step.region.is_some();
        if ui.checkbox(&mut limited, page.tr("Limit image search to a region")).changed() {
            step.region = limited.then_some([0, 0, reference.0, reference.1]);
        }
        let mut values = step.region.unwrap_or([0, 0, reference.0, reference.1]);
        ui.add_enabled_ui(limited, |ui| rectangle(ui, page, &page.tr("Search region · reference coordinates"), &mut values));
        if limited {
            step.region = Some(values);
        }

        section(ui, page.tr("Template image"));
        muted(ui, if step.image.is_empty() { page.tr("No image selected") } else { step.image.clone() });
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
        if let Some(image) = &self.image {
            let texture = self.texture.get_or_insert_with(|| {
                let size = [image.width() as usize, image.height() as usize];
                ui.ctx().load_texture("workflow-template", egui::ColorImage::from_rgb(size, image.as_raw()), egui::TextureOptions::LINEAR)
            });
            let (w, h) = (image.width() as f32, image.height() as f32);
            let scale = (ui.available_width().clamp(120.0, 480.0) / w).min(220.0 / h).min(1.0);
            ui.image((texture.id(), egui::vec2(w * scale, h * scale)));
        }
        let busy = page.m.visual.busy;
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!busy, egui::Button::new(page.tr("Import image"))).clicked() {
                let token = self.request();
                page.cmd(Command::VisualImport(token));
            }
            if ui.add_enabled(!busy, egui::Button::new(page.tr("Capture game"))).clicked() {
                let token = self.request();
                page.cmd(Command::VisualCapture { token, pattern: game.to_string(), width: reference.0, height: reference.1 });
            }
            if ui.add_enabled(!busy, egui::Button::new(page.tr("Test recognition"))).clicked() {
                if step.image.is_empty() {
                    self.say("Choose a template image first.", true);
                } else {
                    page.cmd(Command::VisualTest { workflow: Box::new(workflow.clone()), step: Box::new(step.clone()) });
                }
            }
        });
        muted(ui, page.tr("Capture and recognition hide this panel for 3 seconds. Keep the matching recognized game focused. Neither sends input."));
        muted(ui, page.tr("Captured images use reference content coordinates, excluding centered letterboxing. Import templates at that same scale. Crop X/Y start at the top-left."));
        rectangle(ui, page, &page.tr("Crop template · image pixels"), &mut self.crop);
        if ui.button(page.tr("Apply crop")).clicked() {
            self.apply_crop(page, step);
        }

        section(ui, page.tr("Actions · run in order"));
        self.action = self.action.min(step.actions.len().saturating_sub(1));
        let kind = |a: &Action| page.tr(match a.kind() {
            "click" => "Click",
            "key" => "Key",
            "wait" => "Wait",
            _ => "Macro",
        });
        let label = |i: usize, a: &Action| format!("{}. {}", i + 1, kind(a));
        let selected = step.actions.get(self.action).map(|a| label(self.action, a)).unwrap_or_default();
        combo("workflow-action", selected, ui.available_width()).show_ui(ui, |ui| {
            for (i, a) in step.actions.iter().enumerate() {
                if ui.selectable_label(i == self.action, label(i, a)).clicked() {
                    self.action = i;
                }
            }
        });
        let kinds = [("click", "Click"), ("key", "Key"), ("wait", "Wait"), ("macro", "Macro")];
        let kind_name = kinds.iter().find(|(k, _)| *k == self.add_kind).map(|(_, n)| page.tr(n)).unwrap_or_default();
        combo("workflow-add-kind", kind_name, ui.available_width()).show_ui(ui, |ui| {
            for (kind, name) in kinds {
                if ui.selectable_label(self.add_kind == kind, page.tr(name)).clicked() {
                    self.add_kind = kind;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add(egui::Button::image(icon(ui.ctx(), "list-add"))).on_hover_text(page.tr("Add action")).clicked() {
                step.actions.push(Action::new(self.add_kind));
                self.action = step.actions.len() - 1;
            }
            if ui.add(egui::Button::image(icon(ui.ctx(), "list-remove"))).on_hover_text(page.tr("Remove action")).clicked() && self.action < step.actions.len() {
                step.actions.remove(self.action);
            }
            if ui.button(page.tr("Action up")).clicked() {
                self.action = swap(&mut step.actions, self.action, -1);
            }
            if ui.button(page.tr("Action down")).clicked() {
                self.action = swap(&mut step.actions, self.action, 1);
            }
        });
        if let Some(action) = step.actions.get_mut(self.action) {
            action_form(ui, page, action, game);
        }
    }

    fn apply_crop(&mut self, page: &mut Page, step: &mut Step) {
        let Some(image) = &self.image else { return self.say("Import or capture an image first.", true) };
        let [x, y, w, h] = self.crop;
        if x + w > i64::from(image.width()) || y + h > i64::from(image.height()) || w < 1 || h < 1 {
            return self.say("Crop must fit inside the image.", true);
        }
        let cropped = gfn_core::image::imageops::crop_imm(image, x as u32, y as u32, w as u32, h as u32).to_image();
        let saved = match page.m.visual.store.as_ref() {
            Some(store) => store.save_image(&cropped),
            None => return self.say("Visual workflows are unavailable.", true),
        };
        match saved {
            Ok(name) => {
                step.image = name.clone();
                self.set_image(cropped, name);
                self.say("Cropped template ready. Save the workflow to keep this change.", false);
            }
            Err(error) => self.say(error.to_string(), true),
        }
    }
}

fn uuid_text() -> String {
    // Python's duplicate uses str(uuid4()): hyphenated.
    let id = new_id();
    format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..])
}

fn action_form(ui: &mut egui::Ui, page: &mut Page, action: &mut Action, game: &str) {
    match action {
        Action::Click { x, y, detected, offset } => {
            ui.checkbox(detected, page.tr("Click detected image center"));
            real(ui, &page.tr("Click X"), x, 0.0, 10000.0, 1.0);
            real(ui, &page.tr("Click Y"), y, 0.0, 10000.0, 1.0);
            real(ui, &page.tr("Center offset X"), &mut offset[0], -10000.0, 10000.0, 1.0);
            real(ui, &page.tr("Center offset Y"), &mut offset[1], -10000.0, 10000.0, 1.0);
        }
        Action::Key { key } => {
            field_label(ui, page.tr("Key (for example Enter or Escape)"));
            ui.add(egui::TextEdit::singleline(key).desired_width(f32::INFINITY));
            if let Err(error) = key_codes(key) {
                ui.label(RichText::new(page.tr(&error.to_string())).color(DANGER).size(12.0));
            }
        }
        Action::Wait { seconds } => real(ui, &page.tr("Wait · seconds"), seconds, 0.0, 600.0, 0.1),
        Action::Macro { macro_id, full } => {
            let macros: Vec<(String, String)> = page
                .m
                .library
                .macros()
                .iter()
                .filter(|m| m.title_re == game && (m.kind == "login" || m.kind == "normal") && !m.hidden && m.enabled)
                .map(|m| (m.id.clone(), format!("{} · {}", m.name, m.kind)))
                .collect();
            field_label(ui, page.tr("Existing macro"));
            let current = macros.iter().find(|(id, _)| id == macro_id).map(|(_, n)| n.clone()).unwrap_or_default();
            combo("workflow-macro", current, ui.available_width()).show_ui(ui, |ui| {
                for (id, name) in &macros {
                    if ui.selectable_label(macro_id == id, name).clicked() {
                        *macro_id = id.clone();
                    }
                }
            });
            ui.checkbox(full, page.tr("Full login (login macros only)"));
        }
    }
}
