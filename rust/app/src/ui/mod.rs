//! The popup's pages, drawn with egui from the shared model: the picker (F9), Macro Studio and
//! Settings. The UI never blocks: anything slow or system-wide goes to the controller.

mod picker;
mod settings;
mod snapshot;
mod studio;
mod vpn;
mod workflows;

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, RichText, Stroke};

use crate::controller::{Command, Event};
use crate::model::{Model, View};

pub const BACKGROUND: Color32 = Color32::from_rgb(0x17, 0x17, 0x19);
pub const SURFACE: Color32 = Color32::from_rgb(0x20, 0x20, 0x24);
pub const RAISED: Color32 = Color32::from_rgb(0x29, 0x29, 0x2e);
pub const HOVER: Color32 = Color32::from_rgb(0x30, 0x30, 0x36);
pub const SELECTED: Color32 = Color32::from_rgb(0x39, 0x39, 0x40);
pub const LINE: Color32 = Color32::from_rgb(0x34, 0x34, 0x3a);
pub const TEXT: Color32 = Color32::from_rgb(0xee, 0xee, 0xf1);
pub const MUTED: Color32 = Color32::from_rgb(0xa5, 0xa5, 0xb0);
pub const ACCENT: Color32 = Color32::from_rgb(0xb4, 0xb0, 0xef);
pub const DANGER: Color32 = Color32::from_rgb(0xf1, 0x97, 0xa0);
pub const SUCCESS: Color32 = Color32::from_rgb(0xa5, 0xcc, 0xb4);

/// What a page needs while drawing: the model (locked for this frame) and the command channel.
pub struct Page<'a> {
    pub m: &'a mut Model,
    send: &'a Sender<Event>,
}

impl Page<'_> {
    pub fn cmd(&self, command: Command) {
        let _ = self.send.send(Event::Ui(command));
    }

    pub fn tr(&self, text: &str) -> String {
        self.m.tr(text)
    }
}

pub struct App {
    model: Arc<Mutex<Model>>,
    send: Sender<Event>,
    picker: picker::State,
    studio: studio::State,
    settings: settings::State,
    reset_seq: u64,
    unfocused_since: Option<Instant>,
    had_focus: bool,
    release: Option<egui::Pos2>,
}

/// The first `assets/fonts/<name>` found beside the executable or above it (a dev build runs
/// from rust/target/<profile>).
fn asset(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).take(5).map(|dir| dir.join("assets").join("fonts").join(name)).find(|path| path.is_file())
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let windows = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    // One font covers Latin and Hangul; egui's own fonts stay as symbol fallbacks.
    let candidates = [asset("PretendardVariable.ttf"), asset("NotoSansKR.ttf"), Some(windows.join(r"Fonts\malgun.ttf"))];
    let Some(bytes) = candidates.into_iter().flatten().find_map(|path| std::fs::read(path).ok()) else {
        return fonts;
    };
    fonts.font_data.insert("app".into(), Arc::new(FontData::from_owned(bytes)));
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "app".into());
    fonts.families.entry(FontFamily::Monospace).or_default().push("app".into());
    fonts
}

pub fn style(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = SURFACE;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = BACKGROUND;
    visuals.faint_bg_color = RAISED;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = SELECTED;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.window_stroke = Stroke::new(1.0, LINE);
    let radius = CornerRadius::same(6);
    for (widget, fill) in [
        (&mut visuals.widgets.noninteractive, SURFACE),
        (&mut visuals.widgets.inactive, RAISED),
        (&mut visuals.widgets.hovered, HOVER),
        (&mut visuals.widgets.active, SELECTED),
        (&mut visuals.widgets.open, SELECTED),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.corner_radius = radius;
        widget.fg_stroke = Stroke::new(1.0, TEXT);
    }
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 30.0;
        for (text_style, size) in [
            (egui::TextStyle::Body, 13.0),
            (egui::TextStyle::Button, 13.0),
            (egui::TextStyle::Heading, 16.0),
            (egui::TextStyle::Small, 11.0),
            (egui::TextStyle::Monospace, 12.5),
        ] {
            if let Some(font) = style.text_styles.get_mut(&text_style) {
                font.size = size;
            }
        }
    });
}

impl App {
    pub fn new(model: Arc<Mutex<Model>>, send: Sender<Event>) -> Self {
        App {
            model,
            send,
            picker: picker::State::default(),
            studio: studio::State::default(),
            settings: settings::State::default(),
            reset_seq: 0,
            unfocused_since: None,
            had_focus: false,
            release: None,
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        if let Some(pos) = self.release.take() {
            raw_input.events.push(button(pos, false));
            ctx.request_repaint();
        }
        let wheel = self.model.lock().ok().and_then(|mut m| (!m.test_wheels.is_empty()).then(|| m.test_wheels.remove(0)));
        if let Some((x, y, dy)) = wheel {
            raw_input.events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
            raw_input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            });
            ctx.request_repaint();
        }
        // Controller navigation arrives as the keys the popup already understands.
        let navs = self.model.lock().map(|mut m| std::mem::take(&mut m.nav)).unwrap_or_default();
        if !navs.is_empty() {
            use gfn_windows::gamepad::Nav;
            let nothing_focused = ctx.memory(|m| m.focused().is_none());
            for nav in navs {
                let (key, shift) = match nav {
                    // Arrows move between controls only once one has focus.
                    Nav::Up | Nav::Down | Nav::Left | Nav::Right if nothing_focused => (egui::Key::Tab, false),
                    Nav::Up => (egui::Key::ArrowUp, false),
                    Nav::Down => (egui::Key::ArrowDown, false),
                    Nav::Left => (egui::Key::ArrowLeft, false),
                    Nav::Right => (egui::Key::ArrowRight, false),
                    Nav::Previous => (egui::Key::Tab, true),
                    Nav::Next => (egui::Key::Tab, false),
                    Nav::Activate => (egui::Key::Enter, false),
                    Nav::Back => (egui::Key::Escape, false),
                };
                let modifiers = if shift { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
                for pressed in [true, false] {
                    raw_input.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                }
            }
            ctx.request_repaint();
        }
        let click = self.model.lock().ok().and_then(|mut m| (!m.test_clicks.is_empty()).then(|| m.test_clicks.remove(0)));
        if let Some((x, y)) = click {
            let pos = egui::pos2(x, y);
            raw_input.events.push(egui::Event::PointerMoved(pos));
            raw_input.events.push(button(pos, true));
            self.release = Some(pos);
            ctx.request_repaint();
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe shows its window after the first frame; the popup stays hidden until the
        // controller shows it.
        let shown = self.model.lock().map(|m| m.visible).unwrap_or(false);
        if !shown {
            self.had_focus = false;
            crate::popup::hide_now();
        }
        let request = self.model.lock().ok().and_then(|mut m| m.snapshot.take());
        if let Some(name) = request {
            let path = gfn_windows::paths::runtime_dir().join(format!("snap-{name}.png"));
            ctx.request_screenshot(move |image| {
                if let Err(error) = snapshot::write_png(&path, &image) {
                    eprintln!("Snapshot failed: {error}");
                }
            });
            ctx.request_repaint();
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        SURFACE.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut guard = self.model.lock().unwrap_or_else(|p| p.into_inner());
        if guard.reset_seq != self.reset_seq {
            self.reset_seq = guard.reset_seq;
            self.picker = picker::State::default();
            self.settings.cancel_capture();
        }
        if let Some(view) = guard.requested_view.take() {
            guard.view = view;
        }
        // Clicking elsewhere hides the popup, as on the Python app's focus-out.
        let focused = ctx.input(|i| i.viewport().focused);
        if guard.visible && focused == Some(true) {
            self.had_focus = true;
        }
        // Only a popup that had focus hides on focus loss (as GTK's focus-out did).
        if guard.visible && self.had_focus && focused == Some(false) {
            let since = *self.unfocused_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_millis(150) {
                self.unfocused_since = None;
                self.had_focus = false;
                let _ = self.send.send(Event::Ui(Command::FocusLost));
            } else {
                ctx.request_repaint_after(Duration::from_millis(160));
            }
        } else {
            self.unfocused_since = None;
        }
        let view = guard.view;
        let mut page = Page { m: &mut guard, send: &self.send };
        let frame = egui::Frame::new().fill(SURFACE).inner_margin(Margin::same(12)).stroke(Stroke::new(1.0, LINE));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| match view {
            View::Picker => self.picker.ui(ui, &mut page),
            View::Studio => self.studio.ui(ui, &mut page),
            View::Settings => self.settings.ui(ui, &mut page),
        });
        // Keep clocks and status fresh while shown.
        if page.m.visible && (page.m.busy || page.m.capture.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

// ----- shared widgets -----

pub fn heading(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(16.0).strong());
}

pub fn section(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add_space(4.0);
    ui.label(RichText::new(text.into()).size(12.0).color(MUTED).strong());
}

pub fn muted(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.label(RichText::new(text.into()).color(MUTED).size(12.0))
}

pub fn status(ui: &mut egui::Ui, page: &Page) {
    if page.m.message.is_empty() {
        return;
    }
    let color = if page.m.warning() { DANGER } else { MUTED };
    ui.add(egui::Label::new(RichText::new(page.tr(&page.m.message)).color(color).size(12.0)).wrap());
}

pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(BACKGROUND).strong()).fill(ACCENT)
}

pub fn danger(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(BACKGROUND).strong()).fill(DANGER)
}

/// A small help mark that shows `detail` on hover.
pub fn help(ui: &mut egui::Ui, detail: &str) {
    ui.add(egui::Label::new(RichText::new("(?)").color(MUTED).size(11.0)).sense(egui::Sense::hover())).on_hover_text(detail);
}

/// A list row: the name on the left, muted detail on the right, both cut to fit.
pub fn row(ui: &mut egui::Ui, selected: bool, name: &str, detail: &str, color: Color32) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::click());
    let fill = if selected {
        SELECTED
    } else if response.hovered() {
        HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 6, fill);
    let line = |text: &str, size: f32, color: Color32, max: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping { max_width: max.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        ui.painter().layout_job(job)
    };
    let detail_galley = line(detail, 11.5, MUTED, rect.width() * 0.45);
    let name_galley = line(name, 14.0, color, rect.width() - detail_galley.size().x - 32.0);
    let middle = rect.center().y;
    ui.painter().galley(egui::pos2(rect.left() + 10.0, middle - name_galley.size().y / 2.0), name_galley, color);
    let x = rect.right() - 10.0 - detail_galley.size().x;
    ui.painter().galley(egui::pos2(x, middle - detail_galley.size().y / 2.0), detail_galley, MUTED);
    response
}

/// A key typed while a shortcut field waits: (Alt=1|Ctrl=2|Shift=4, VK) for F1–F12, or the
/// edit keys as Err.
pub enum Typed {
    Chord((u32, u32)),
    Clear,
    Cancel,
    Other,
}

pub fn typed_key(ui: &egui::Ui) -> Option<Typed> {
    ui.input(|input| {
        for event in &input.events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = event {
                let mask = u32::from(modifiers.alt) | (u32::from(modifiers.ctrl) << 1) | (u32::from(modifiers.shift) << 2);
                let function = [
                    egui::Key::F1,
                    egui::Key::F2,
                    egui::Key::F3,
                    egui::Key::F4,
                    egui::Key::F5,
                    egui::Key::F6,
                    egui::Key::F7,
                    egui::Key::F8,
                    egui::Key::F9,
                    egui::Key::F10,
                    egui::Key::F11,
                    egui::Key::F12,
                ]
                .iter()
                .position(|k| k == key);
                return Some(match (key, function) {
                    (_, Some(index)) => Typed::Chord((mask, 0x70 + index as u32)),
                    (egui::Key::Escape, _) => Typed::Cancel,
                    (egui::Key::Backspace | egui::Key::Delete, _) => Typed::Clear,
                    _ => Typed::Other,
                });
            }
        }
        None
    })
}
