//! The app's look: colours, the button, entry and checkbox styles, Pretendard and
//! the Adwaita symbolic icons. It follows the earlier GTK version.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Frame, Margin, Shadow, Stroke,
    TextureHandle, TextureOptions, UiKind, Vec2,
};
use egui::epaint::text::VariationCoords;
use egui::class::HasClasses as _;
use egui::theme::StyleProvider;
use egui::widget_style::{AtomLayoutStyle, ButtonStyle, CheckboxStyle, StyleArgs, TextEditStyle, TextVisuals, WidgetState};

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
/// The dev copy's outline and tag.
pub const DEV: Color32 = Color32::from_rgb(0xf0, 0xb4, 0x5a);
pub const SUCCESS: Color32 = Color32::from_rgb(0xa5, 0xcc, 0xb4);
const ACCENT_HOVER: Color32 = Color32::from_rgb(0xc6, 0xc2, 0xfb);
const ON_ACCENT: Color32 = Color32::from_rgb(0x20, 0x20, 0x27);
const DANGER_HOVER: Color32 = Color32::from_rgb(0x42, 0x2a, 0x30);
const CHECK_BORDER: Color32 = Color32::from_rgb(0x69, 0x69, 0x73);

/// Button classes.
pub const PRIMARY: &str = "primary";
pub const DANGER_CLASS: &str = "danger";
pub const TOOL_ACTIVE: &str = "tool-active";
pub const INFO: &str = "info";
pub const SECONDARY: &str = "secondary";

const WEIGHTS: [u16; 3] = [500, 600, 700];

/// Pretendard at a CSS font-weight (400 is the default family).
pub fn weight(weight: u16) -> FontFamily {
    match weight {
        0..=450 => FontFamily::Proportional,
        451..=550 => FontFamily::Name("w500".into()),
        551..=650 => FontFamily::Name("w600".into()),
        _ => FontFamily::Name("w700".into()),
    }
}

pub fn font(size: f32, weight_value: u16) -> FontId {
    FontId::new(size, weight(weight_value))
}

/// The first `assets/fonts/<name>` found beside the executable or above it (a dev build runs
/// from rust/target/<profile>).
pub fn asset(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).take(5).map(|dir| dir.join("assets").join("fonts").join(name)).find(|path| path.is_file())
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let windows = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    // One font covers Latin and Hangul; egui's own fonts stay as symbol fallbacks.
    let candidates = [asset("PretendardVariable.ttf"), Some(windows.join(r"Fonts\malgun.ttf"))];
    let Some(bytes) = candidates.into_iter().flatten().find_map(|path| std::fs::read(path).ok()) else {
        return fonts;
    };
    let bytes: Arc<Vec<u8>> = Arc::new(bytes);
    let face = |value: f32| {
        FontData::from_blob(bytes.clone(), 0)
            .tweak(FontTweak { coords: VariationCoords::new([(b"wght", value)]), ..Default::default() })
    };
    fonts.font_data.insert("app".into(), Arc::new(face(400.0)));
    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "app".into());
    fonts.families.entry(FontFamily::Monospace).or_default().push("app".into());
    for value in WEIGHTS {
        let name = format!("app-{value}");
        fonts.font_data.insert(name.clone(), Arc::new(face(f32::from(value))));
        let mut family = vec![name];
        family.extend(fallbacks.iter().cloned());
        fonts.families.insert(weight(value), family);
    }
    fonts
}

pub fn style(ctx: &egui::Context) {
    // egui quits on Ctrl+Q by itself; this app keeps working in the background.
    ctx.options_mut(|o| o.quit_shortcuts.clear());
    ctx.set_fonts(fonts());
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = RAISED;
    visuals.extreme_bg_color = SURFACE;
    visuals.text_edit_bg_color = Some(SURFACE);
    visuals.faint_bg_color = RAISED;

    visuals.override_text_color = None;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = SELECTED;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.window_stroke = Stroke::new(1.0, LINE);
    visuals.window_shadow = Shadow::NONE;
    visuals.popup_shadow = Shadow::NONE;
    visuals.window_corner_radius = CornerRadius::same(6);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.disabled_alpha = 0.55;
    visuals.weak_text_color = Some(Color32::from_rgb(0x86, 0x86, 0x90));
    let radius = CornerRadius::same(5);
    for (widget, fill, text) in [
        (&mut visuals.widgets.noninteractive, Color32::TRANSPARENT, TEXT),
        (&mut visuals.widgets.inactive, Color32::TRANSPARENT, TEXT),
        (&mut visuals.widgets.hovered, HOVER, TEXT),
        (&mut visuals.widgets.active, SELECTED, TEXT),
        (&mut visuals.widgets.open, SELECTED, TEXT),
    ] {
        widget.bg_fill = SURFACE;
        widget.weak_bg_fill = fill;
        widget.corner_radius = radius;
        widget.fg_stroke = Stroke::new(1.0, text);
        widget.bg_stroke = Stroke::new(1.0, LINE);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(7.0, 5.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.icon_width = 14.0;
        style.spacing.icon_width_inner = 8.0;
        style.spacing.icon_spacing = 6.0;
        style.spacing.menu_margin = Margin::same(4);
        style.spacing.window_margin = Margin::symmetric(10, 6);
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.spacing.scroll.bar_width = 4.0;
        style.spacing.scroll.floating_allocated_width = 0.0;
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
        if let Some(font) = style.text_styles.get_mut(&egui::TextStyle::Button) {
            font.family = weight(500);
        }
        if let Some(font) = style.text_styles.get_mut(&egui::TextStyle::Heading) {
            font.family = weight(700);
        }
    });
    ctx.add_widget_theme::<ButtonStyle>(Gtk);
    ctx.add_widget_theme::<TextEditStyle>(Gtk);
    ctx.add_widget_theme::<CheckboxStyle>(Gtk);
}

/// The GTK CSS as egui widget styles.
#[derive(Debug, Clone, Copy)]
struct Gtk;

/// A GTK box: `padding` inside a 1 px border, the border drawn in `stroke`.
fn gtk_frame(fill: Color32, stroke: Color32, padding: (i8, i8)) -> Frame {
    Frame {
        fill,
        corner_radius: CornerRadius::same(5),
        inner_margin: Margin::symmetric(padding.0 + 1, padding.1 + 1),
        ..Default::default()
    }
    .apply_stroke_and_expansion_without_layout_shift(Stroke::new(1.0, stroke), 0.0)
}

impl StyleProvider<ButtonStyle> for Gtk {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let state = args.state;
        let hovered = state == WidgetState::Hovered;
        let pressed = state == WidgetState::Active;
        let class = |name: &str| args.classes.has_class(name);
        let in_menu = args.stack.contained_in(UiKind::Menu) || args.stack.contained_in(UiKind::Popup);
        let selected = class(egui::Button::CLASS_SELECTED.as_str());
        let mut text = TEXT;
        let mut stroke = Color32::TRANSPARENT;
        let mut padding = (7, 5);
        let mut weight_value = 500;
        let mut min_height = 28.0;
        let mut fill = if selected || pressed {
            SELECTED
        } else if hovered {
            HOVER
        } else {
            Color32::TRANSPARENT
        };
        if class(egui::ComboBox::CLASS.as_str()) {
            fill = if hovered { HOVER } else { SURFACE };
            stroke = LINE;
            padding = (7, 4);
            weight_value = 400;
            min_height = 32.0;
        } else if in_menu {
            // menuitem { padding: 6px 10px } with menuitem:hover { background: selected }.
            fill = if selected || hovered || pressed { SELECTED } else { Color32::TRANSPARENT };
            padding = (9, 5);
            weight_value = 400;
        } else if class(PRIMARY) {
            fill = if hovered { ACCENT_HOVER } else { ACCENT };
            text = ON_ACCENT;
            weight_value = 600;
        } else if class(DANGER_CLASS) {
            text = DANGER;
            if hovered {
                fill = DANGER_HOVER;
            }
        } else if class(TOOL_ACTIVE) {
            text = SUCCESS;
            fill = RAISED;
        } else if class(INFO) {
            padding = (2, 2);
            text = if hovered { TEXT } else { MUTED };
            min_height = 0.0;
        } else if class(SECONDARY) && !hovered && !pressed {
            fill = RAISED;
        }
        // Keyboard focus draws the accent outline (button:focus).
        if pressed && !args.ctx.input(|i| i.pointer.any_down()) {
            stroke = ACCENT;
            if !selected {
                fill = if class(PRIMARY) { ACCENT } else if class(TOOL_ACTIVE) { RAISED } else { Color32::TRANSPARENT };
            }
        }
        let font = FontId::new(13.0, weight(weight_value));
        ButtonStyle {
            atom_layout: AtomLayoutStyle {
                min_size: Vec2::new(0.0, min_height),
                gap: 4.0,
                frame: gtk_frame(fill, stroke, padding),
                text_style: TextVisuals { font_id: font, color: text },
                image_tint: text,
                ..Default::default()
            },
        }
    }
}

impl StyleProvider<TextEditStyle> for Gtk {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let read_only = args.classes.has_class(egui::TextEdit::CLASS_READ_ONLY.as_str());
        let stroke = if args.state == WidgetState::Active && !read_only { ACCENT } else { LINE };
        let fill = if read_only { Color32::TRANSPARENT } else { SURFACE };
        TextEditStyle {
            atom_layout: AtomLayoutStyle {
                frame: gtk_frame(fill, stroke, (8, 4)),
                min_size: Vec2::new(0.0, 32.0),
                gap: 6.0,
                text_style: TextVisuals { font_id: FontId::proportional(13.0), color: TEXT },
                align2: Some(egui::Align2::LEFT_TOP),
                ..Default::default()
            },
            hint_text_color: MUTED,
            prefix_suffix_color: MUTED,
        }
    }
}

impl StyleProvider<CheckboxStyle> for Gtk {
    fn style(&mut self, args: &StyleArgs<'_>) -> CheckboxStyle {
        let text = if args.state == WidgetState::Noninteractive { MUTED } else { TEXT };
        CheckboxStyle {
            atom_layout: AtomLayoutStyle {
                min_size: Vec2::splat(22.0),
                gap: 8.0,
                frame: Frame::new(),
                text_style: TextVisuals { font_id: FontId::proportional(13.0), color: text },
                ..Default::default()
            },
            checkbox_size: 14.0,
            check_size: 8.0,
            checkbox_frame: Frame {
                fill: SURFACE,
                corner_radius: CornerRadius::same(3),
                stroke: Stroke::new(1.0, if args.state == WidgetState::Hovered { MUTED } else { CHECK_BORDER }),
                ..Default::default()
            },
            check_stroke: Stroke::new(2.0, ACCENT),
        }
    }
}

// ----- icons -----

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[$(($name, include_bytes!(concat!("../../assets/icons/", $name, ".png")))),*];
    };
}

icons!(
    "action-unavailable",
    "dialog-information",
    "dialog-password",
    "dialog-warning",
    "document-edit",
    "document-open",
    "document-open-recent",
    "document-save",
    "document-save-as",
    "edit-clear",
    "edit-copy",
    "edit-undo",
    "emblem-system",
    "filter",
    "find-location",
    "go-down",
    "go-previous",
    "go-up",
    "help-about",
    "image-x-generic",
    "input-gaming",
    "input-mouse",
    "list-add",
    "list-remove",
    "media-playback-start",
    "media-playback-stop",
    "media-record",
    "media-skip-forward",
    "network-vpn",
    "object-select",
    "open-menu",
    "pan-down",
    "pan-end",
    "preferences-system",
    "system-search",
    "user-trash",
    "view-conceal",
    "view-grid",
    "view-list",
    "view-more",
    "view-refresh",
    "view-reveal",
    "window-close",
);

fn texture(ctx: &egui::Context, name: &str) -> Option<TextureHandle> {
    let id = egui::Id::NULL.with(("gtk-icon", name));
    if let Some(handle) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(handle);
    }
    let bytes = ICONS.iter().find(|(icon, _)| *icon == name)?.1;
    let image = gfn_core::image::load_from_memory_with_format(bytes, gfn_core::image::ImageFormat::Png).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    let options = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
    let handle = ctx.load_texture(format!("icon-{name}"), color, options);
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    Some(handle)
}

/// A 16 px symbolic icon; white, so a button's text color tints it.
pub fn icon(ctx: &egui::Context, name: &str) -> egui::Image<'static> {
    sized_icon(ctx, name, 16.0)
}

pub fn sized_icon(ctx: &egui::Context, name: &str, size: f32) -> egui::Image<'static> {
    let size = egui::vec2(size, size);
    match texture(ctx, name) {
        Some(handle) => egui::Image::from_texture(egui::load::SizedTexture::new(handle.id(), size)).fit_to_exact_size(size),
        None => egui::Image::from_texture(egui::load::SizedTexture::new(egui::TextureId::default(), size)).tint(Color32::TRANSPARENT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether Ctrl+Q asks the window to close.
    fn ctrl_q_closes(ctx: &egui::Context) -> bool {
        let modifiers = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
        let key = egui::Event::Key { key: egui::Key::Q, physical_key: None, pressed: true, repeat: false, modifiers };
        let input = egui::RawInput { events: vec![key], ..Default::default() };
        let mut output = ctx.run_ui(input, |_| {});
        output.textures_delta.clear(); // Nothing is drawn.
        output.viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::Close))
    }

    #[test]
    fn ctrl_q_does_not_quit() {
        assert!(ctrl_q_closes(&egui::Context::default())); // What egui does by itself.
        let ctx = egui::Context::default();
        style(&ctx);
        assert!(!ctrl_q_closes(&ctx));
    }
}
