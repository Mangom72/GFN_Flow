//! The popup's pages, drawn with egui from the shared model: the picker (F9), Macro Studio and
//! Settings. The UI never blocks: anything slow or system-wide goes to the controller.

mod cloud;
mod discord;
mod picker;
mod remaps;
mod settings;
mod snapshot;
mod studio;
mod theme;
mod vpn;
mod workflows;

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Margin, RichText};
use egui::class::HasClasses as _;

use crate::controller::{Command, Event};
use crate::model::{Model, View};
pub use theme::*;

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
    /// Input still to send for a test click or drag, one entry per frame.
    script: std::collections::VecDeque<Vec<egui::Event>>,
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
            script: Default::default(),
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
        if let Some(events) = self.script.pop_front() {
            raw_input.events.extend(events);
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
        let keys = self.model.lock().map(|mut m| std::mem::take(&mut m.test_keys)).unwrap_or_default();
        for entry in keys {
            if let Some(text) = entry.strip_prefix("t:") {
                raw_input.events.push(egui::Event::Text(text.to_string()));
            } else if let Some(name) = entry.strip_prefix("k:") {
                let (name, modifiers) = match name.strip_prefix("Ctrl+") {
                    Some(name) => (name, egui::Modifiers::CTRL | egui::Modifiers::COMMAND),
                    None => (name, egui::Modifiers::NONE),
                };
                if let Some(key) = egui::Key::from_name(name) {
                    for pressed in [true, false] {
                        raw_input.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                    }
                }
            }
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
            self.script.push_back(vec![button(pos, false)]);
            ctx.request_repaint();
        }
        let drag = self.model.lock().ok().and_then(|mut m| (!m.test_drags.is_empty()).then(|| m.test_drags.remove(0)));
        if let Some([x0, y0, x1, y1]) = drag {
            let (from, to) = (egui::pos2(x0, y0), egui::pos2(x1, y1));
            raw_input.events.push(egui::Event::PointerMoved(from));
            raw_input.events.push(button(from, true));
            let half = egui::Event::PointerMoved(from.lerp(to, 0.5));
            self.script.extend([vec![half], vec![egui::Event::PointerMoved(to)], vec![button(to, false)]]);
            ctx.request_repaint();
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe shows its window after the first frame; the popup stays hidden until the
        // controller shows it.
        let (shown, waiting) = self.model.lock().map(|m| (m.visible, m.capture.is_some())).unwrap_or_default();
        // Alt+F4 while a field waits for a key is that key, not a wish to quit.
        if waiting && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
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
        BACKGROUND.to_normalized_gamma_f32()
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
        let frame = egui::Frame::new().fill(BACKGROUND).inner_margin(Margin::same(16));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| match view {
            View::Picker => self.picker.ui(ui, &mut page),
            View::Studio => self.studio.ui(ui, &mut page),
            View::Settings => self.settings.ui(ui, &mut page),
        });
        if page.m.dev {
            dev_mark(&ctx, &page.tr("Dev build"));
        }
        // Keep clocks and status fresh while shown.
        if page.m.visible && (page.m.busy || page.m.capture.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

/// The dev copy's mark: an outline round the window and a tag in the top margin.
fn dev_mark(ctx: &egui::Context, text: &str) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique(0x0de7)));
    let screen = ctx.content_rect();
    painter.rect_stroke(screen.shrink(1.0), 0.0, egui::Stroke::new(2.0, DEV), egui::StrokeKind::Inside);
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(10.0), BACKGROUND);
    let tag = egui::Rect::from_min_size(
        egui::pos2(screen.center().x - galley.size().x / 2.0 - 6.0, screen.top()),
        galley.size() + egui::vec2(12.0, 2.0),
    );
    painter.rect_filled(tag, egui::CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 }, DEV);
    painter.galley(tag.min + egui::vec2(6.0, 1.0), galley, BACKGROUND);
}

// ----- shared widgets -----

pub const REFERENCE_INFO: &str = "The game screen size that the click positions were made for. Clicks are scaled from it to your GFN window. Change it only if clicks land in the wrong place.";

/// A unix time as local "MM-DD HH:MM".
pub fn local_time(seconds: f64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = ((seconds + 11_644_473_600.0) * 10_000_000.0) as u64;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&file, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return String::new();
        }
        format!("{:02}-{:02} {:02}:{:02}", local.wMonth, local.wDay, local.wHour, local.wMinute)
    }
}


/// The page title (.heading: 16 px, weight 700).
pub fn heading(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text.into()).font(font(16.0, 700)).color(TEXT)).truncate())
}

/// A muted section title (.section: 12 px, weight 600).
pub fn section(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).font(font(12.0, 600)).color(MUTED));
}

/// Muted secondary text (.muted: 11 px).
pub fn muted(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text.into()).color(MUTED).size(11.0)).wrap())
}

/// The status line under the header: muted guidance, or the error color for failures.
pub fn status(ui: &mut egui::Ui, page: &Page) {
    if page.m.message.is_empty() {
        return;
    }
    let color = if page.m.warning() { DANGER } else { MUTED };
    ui.add(egui::Label::new(RichText::new(page.tr(&page.m.message)).color(color).size(11.0)).wrap());
}

pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(text.into()).with_class(PRIMARY)
}

/// An icon-only button (Gtk.Button.new_from_icon_name); the tooltip names it.
pub fn icon_button(ui: &mut egui::Ui, name: &str, tip: &str, enabled: bool) -> egui::Response {
    icon_button_class(ui, name, tip, enabled, None)
}

pub fn icon_button_class(ui: &mut egui::Ui, name: &str, tip: &str, enabled: bool, class: Option<&'static str>) -> egui::Response {
    let mut button = egui::Button::image(icon(ui.ctx(), name));
    if let Some(class) = class {
        button = button.with_class(class);
    }
    let response = ui.add_enabled(enabled, button);
    if tip.is_empty() { response } else { response.on_hover_text(tip).on_disabled_hover_text(tip) }
}

/// An icon followed by its label (labeled=True in the GTK app).
pub fn labeled(ctx: &egui::Context, name: &str, text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::image_and_text(icon(ctx, name), text.into())
}

/// A small (i) mark: hovering explains, and a click keeps the explanation open.
pub fn help(ui: &mut egui::Ui, detail: &str) {
    let response = icon_button_class(ui, "help-about", "", true, Some(INFO));
    let shown = egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.set_max_width(300.0);
                ui.add(egui::Label::new(detail).wrap());
            });
        })
        .is_some();
    if !shown {
        response.on_hover_text(detail);
    }
}

/// A collapsible group title as the GTK expanders drew it: arrow, "Title  count".
/// Returns whether the group is open.
pub fn group_header(ui: &mut egui::Ui, id: egui::Id, title: &str, count: usize, tip: &str) -> bool {
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let arrow = if open { "pan-down" } else { "pan-end" };
    let image_rect = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 8.0), egui::vec2(16.0, 16.0));
    icon(ui.ctx(), arrow).tint(TEXT).paint_at(ui, image_rect);
    let mut job = egui::text::LayoutJob::default();
    let format = |size: f32, w: u16, color: Color32| egui::TextFormat { font_id: font(size, w), color, valign: egui::Align::Center, ..Default::default() };
    job.append(title, 0.0, format(12.0, 600, TEXT));
    job.append(&format!("  {count}"), 0.0, format(11.0, 400, MUTED));
    let galley = ui.painter().layout_job(job);
    let pos = egui::pos2(rect.left() + 20.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, TEXT);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 5, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
    }
    if !tip.is_empty() {
        response.on_hover_text(tip);
    }
    open
}

/// What an empty group is for, so the two kinds of macros explain themselves.
pub fn empty_group(kind: &str) -> &'static str {
    if kind == "login" { "None yet · signs in to a game for you" } else { "None yet · repeats clicks and keys you record" }
}

/// The empty line of a group (.macro-empty).
pub fn group_empty(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new().inner_margin(Margin::symmetric(20, 6)).show(ui, |ui| {
        ui.label(RichText::new(text).color(MUTED).size(12.0));
    });
}

/// A macro row: the name (14 px, 600) over a muted meta line, as macro_markup drew it.
pub fn row(ui: &mut egui::Ui, selected: bool, name: &str, detail: &str, color: Color32) -> egui::Response {
    let width = ui.available_width();
    let height = if detail.is_empty() { 30.0 } else { 44.0 };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0, SELECTED);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 5, HOVER);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 0, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
    }
    let line = |text: &str, font_id: egui::FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font_id, color);
        job.wrap = egui::text::TextWrapping { max_width: (rect.width() - 40.0).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        ui.painter().layout_job(job)
    };
    let name_galley = line(name, font(14.0, 600), color);
    let elided = name_galley.elided;
    let left = rect.left() + 20.0;
    if detail.is_empty() {
        ui.painter().galley(egui::pos2(left, rect.center().y - name_galley.size().y / 2.0), name_galley, color);
    } else {
        let detail_galley = line(detail, font(11.0, 400), MUTED);
        let total = name_galley.size().y + detail_galley.size().y;
        let top = rect.center().y - total / 2.0;
        let name_height = name_galley.size().y;
        ui.painter().galley(egui::pos2(left, top), name_galley, color);
        ui.painter().galley(egui::pos2(left, top + name_height), detail_galley, MUTED);
    }
    // The tooltip would cover the next row, so it appears only when the name does not fit.
    if elided { response.on_hover_text(name) } else { response }
}

/// A page's scroll area. Its bar runs in the page margin, so it never covers the right edge of
/// the content, which keeps the page's width.
pub fn scroll(ui: &mut egui::Ui, area: egui::ScrollArea, contents: impl FnOnce(&mut egui::Ui)) {
    const GUTTER: f32 = 8.0;
    let page = ui.available_rect_before_wrap();
    let wide = page.with_max_x(page.max.x + GUTTER);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(wide));
    area.show(&mut child, |ui| {
        ui.set_max_width(page.width());
        contents(ui);
    });
    let used = child.min_rect();
    ui.advance_cursor_after_rect(used.with_max_x(page.max.x));
}

/// A horizontal rule in the line color with `space` above and below (.context-bar border).
pub fn rule(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1.0, LINE));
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

// ----- GTK form controls -----

/// A field caption (.field-label: muted, 11 px).
pub fn field_label(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text.into()).color(MUTED).size(11.0)).wrap())
}

/// A full-width ComboBoxText: the field look with a chevron.
pub fn combo(id: impl egui::AsIdSalt, selected: impl Into<String>, width: f32) -> egui::ComboBox<'static> {
    egui::ComboBox::from_id_salt(id)
        .selected_text(RichText::new(selected.into()).font(font(13.0, 500)))
        .width(width)
        .height(320.0)
        .icon(|ui, rect, _visuals, _open| {
            let image = egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0));
            icon(ui.ctx(), "pan-down").tint(TEXT).paint_at(ui, image);
        })
}

/// A GTK check button: a 14 px box, filled with the accent and checked in dark when on.
pub fn check(ui: &mut egui::Ui, value: &mut bool, text: impl Into<String>) -> egui::Response {
    let text = text.into();
    let max = (ui.available_width() - 22.0).max(40.0);
    let galley = ui.painter().layout(text, egui::FontId::proportional(13.0), TEXT, max);
    let height = galley.size().y.max(14.0) + 6.0;
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(22.0 + galley.size().x, height), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    let middle = rect.center().y;
    let square = egui::Rect::from_min_size(egui::pos2(rect.left() + 2.0, middle - 7.0), egui::vec2(14.0, 14.0));
    let painter = ui.painter();
    if *value {
        painter.rect_filled(square, 3, ACCENT);
        let points = [square.left_top() + egui::vec2(3.2, 7.2), square.left_top() + egui::vec2(6.0, 10.0), square.left_top() + egui::vec2(11.0, 4.2)];
        painter.add(egui::Shape::line(points.to_vec(), egui::Stroke::new(2.0, Color32::from_rgb(0x20, 0x20, 0x27))));
    } else {
        let border = if response.hovered() && enabled { MUTED } else { Color32::from_rgb(0x69, 0x69, 0x73) };
        painter.rect(square, 3, SURFACE, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside);
    }
    if response.has_focus() {
        painter.rect_stroke(square.expand(2.0), 4, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
    }
    painter.galley(egui::pos2(rect.left() + 22.0, middle - galley.size().y / 2.0), galley, TEXT);
    response
}

/// A GTK SpinButton: the number entry with − and + inside the field frame. Returns true when
/// the value changed.
pub fn spin(ui: &mut egui::Ui, text: &mut String, range: std::ops::RangeInclusive<i64>, width: f32) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0, LINE))
        .corner_radius(5)
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(width - 20.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.spacing_mut().button_padding = egui::vec2(5.0, 5.0);
                let buttons = 56.0;
                let entry = ui.add(egui::TextEdit::singleline(text).desired_width((ui.available_width() - buttons - 8.0 - 16.0).max(30.0)).min_size(egui::vec2(0.0, 30.0)));
                changed |= entry.changed();
                ui.add_space(8.0);
                let current = text.trim().parse::<i64>().ok();
                for (name, delta) in [("list-remove", -1), ("list-add", 1)] {
                    let next = current.map(|v| (v + delta).clamp(*range.start(), *range.end()));
                    let enabled = next.is_some() && next != current;
                    if ui.add_enabled(enabled, egui::Button::image(sized_icon(ui.ctx(), name, 14.0)).min_size(egui::vec2(28.0, 26.0))).clicked()
                        && let Some(next) = next
                    {
                        *text = next.to_string();
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// A GTK Expander title: arrow, then the label in the muted 12 px expander text. Returns
/// whether it is open.
pub fn expander(ui: &mut egui::Ui, open: &mut bool, text: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.0), MUTED);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0 + galley.size().x, 20.0), egui::Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    let color = if response.hovered() { TEXT } else { MUTED };
    let image = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 8.0), egui::vec2(16.0, 16.0));
    icon(ui.ctx(), if *open { "pan-down" } else { "pan-end" }).tint(color).paint_at(ui, image);
    ui.painter().galley(egui::pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0), galley, color);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 3, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
    }
    response
}

/// A plain Gtk.Notebook header: muted titles, the open one underlined in the accent.
pub fn text_tabs(ui: &mut egui::Ui, titles: &[String], open: &mut usize) {
    let top = ui.cursor().top();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (index, title) in titles.iter().enumerate() {
            let galley = ui.painter().layout_no_wrap(title.clone(), egui::FontId::proportional(13.0), TEXT);
            let (rect, response) = ui.allocate_exact_size(egui::vec2((galley.size().x + 6.0).max(34.0), 32.0), egui::Sense::click());
            let active = *open == index;
            let color = if active || response.hovered() { TEXT } else { MUTED };
            ui.painter().galley(rect.center() - egui::vec2(galley.size().x / 2.0, 1.0 + galley.size().y / 2.0), galley, color);
            if active {
                let line = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 2.0), rect.max);
                ui.painter().rect_filled(line, 0, ACCENT);
            }
            if response.has_focus() {
                ui.painter().rect_stroke(rect, 3, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
            }
            if response.clicked() {
                *open = index;
            }
        }
    });
    ui.painter().hline(ui.max_rect().x_range(), top + 32.5, egui::Stroke::new(1.0, LINE));
}

/// A Gtk.Switch: a 46×26 pill, the accent when on, with a light knob.
pub fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(46.0, 26.0), egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let painter = ui.painter();
    let (fill, border) = if *on { (ACCENT, ACCENT) } else { (SURFACE, LINE) };
    let fade = if ui.is_enabled() { 1.0 } else { 0.5 };
    painter.rect(rect, 13, fill.gamma_multiply(fade), egui::Stroke::new(1.0, border.gamma_multiply(fade)), egui::StrokeKind::Inside);
    let x = egui::lerp((rect.left() + 13.0)..=(rect.right() - 13.0), t);
    painter.circle_filled(egui::pos2(x, rect.center().y), 11.0, TEXT.gamma_multiply(fade));
    if response.has_focus() {
        painter.rect_stroke(rect.expand(1.0), 14, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Outside);
    }
    response
}

/// A section that opens a new block (.context-bar on a .section): a rule, then the muted title.
pub fn bar_section(ui: &mut egui::Ui, title: &str, info: Option<&str>) {
    ui.add_space(8.0);
    rule(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        section(ui, title);
        if let Some(info) = info {
            help(ui, info);
        }
    });
}

/// A compact ComboBoxText sized to its longest option, as GTK draws one in a settings row.
pub fn fit_combo(ui: &egui::Ui, id: impl egui::AsIdSalt, selected: &str, options: &[String]) -> egui::ComboBox<'static> {
    let widest = options
        .iter()
        .map(|o| ui.painter().layout_no_wrap(o.clone(), font(13.0, 500), TEXT).size().x)
        .fold(0.0_f32, f32::max);
    combo(id, selected, widest + 14.0 + 16.0 + 10.0)
}
