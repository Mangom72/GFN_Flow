//! Small always-on-top status windows (recording, playback, anti-AFK). They never take focus;
//! passive ones also let clicks through to the game underneath.

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::{
    AddFontResourceExW, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreatePen, CreateSolidBrush, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint, FR_PRIVATE, FillRect, GetDC, GetDIBits, GetMonitorInfoW,
    GetStockObject, GetTextExtentPoint32W, HDC, HFONT, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, NULL_BRUSH, PAINTSTRUCT, PS_SOLID, Polygon, Polyline, ReleaseDC, RoundRect, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_TOPMOST, IDC_ARROW, IDC_HAND, LWA_ALPHA,
    LoadCursorW, MSG, PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetCursor,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage, WM_APP, WM_LBUTTONUP, WM_PAINT,
    WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP, GetWindowLongPtrW, SetWindowLongPtrW, GWLP_USERDATA, CREATESTRUCTW, WM_NCCREATE,
};

use crate::{desktops, wide};

const WM_REFRESH: u32 = WM_APP + 10;

fn rgb(hex: u32) -> COLORREF {
    ((hex & 0xff) << 16) | (hex & 0xff00) | ((hex >> 16) & 0xff)
}

const BACKGROUND: u32 = 0x202024;
const LINE: u32 = 0x34343a;
const TEXT: u32 = 0xeeeef1;
const MUTED: u32 = 0xa5a5b0;
const ACCENT: u32 = 0xb4b0ef;
const DANGER: u32 = 0xf197a0;
const SUCCESS: u32 = 0xa5ccb4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dot {
    #[default]
    Play,
    Record,
    Done,
    Stopped,
    Failed,
    Mouse,
}

impl Dot {
    fn color(self) -> u32 {
        match self {
            Dot::Play | Dot::Mouse => ACCENT,
            Dot::Record => DANGER,
            Dot::Done => SUCCESS,
            Dot::Stopped => MUTED,
            Dot::Failed => DANGER,
        }
    }
}

/// What a HUD shows. Empty fields are left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HudContent {
    pub dot: Dot,
    /// Elapsed time, first on the top row.
    pub clock: String,
    /// Short status after the clock ("42%", "3 actions", "Anti-AFK on").
    pub count: String,
    /// The stop key shown at the right ("F9"), or empty.
    pub key: String,
    /// A row of small counters ("↻ 1/2", "# 3/12", "Σ 14/24").
    pub stats: Vec<String>,
    /// The second line: the latest action or a hint.
    pub detail: String,
    /// Only the dot, as a small square.
    pub compact: bool,
    /// Logical width when not compact.
    pub width: i32,
    /// Hover text.
    pub tooltip: String,
}

struct State {
    content: HudContent,
    /// The game window rect the HUD belongs to; its monitor decides placement.
    anchor: (i32, i32, i32, i32),
    visible: bool,
    clickable: bool,
    on_click: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub struct Hud {
    hwnd: usize,
    state: Arc<Mutex<State>>,
}

/// The face HUD text uses: Pretendard once `use_font` loaded it, as in the GTK HUDs.
static FACE: OnceLock<&'static str> = OnceLock::new();

/// Make the app font available to the HUDs (process-private, like the GTK app's bundled font).
pub fn use_font(path: &std::path::Path) -> bool {
    let added = unsafe { AddFontResourceExW(wide(&path.to_string_lossy()).as_ptr(), FR_PRIVATE, std::ptr::null()) } > 0;
    if added {
        let _ = FACE.set("Pretendard Variable");
    }
    added
}

fn font(height: i32, weight: i32) -> HFONT {
    let face = wide(FACE.get().copied().unwrap_or("Segoe UI"));
    unsafe { CreateFontW(-height, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr()) }
}

fn draw_text(hdc: HDC, text: &str, rect: &mut RECT, flags: u32) {
    let units: Vec<u16> = text.encode_utf16().collect();
    unsafe { DrawTextW(hdc, units.as_ptr(), units.len() as i32, rect, flags | DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER) };
}

fn text_width(hdc: HDC, text: &str) -> i32 {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE { cx: 0, cy: 0 };
    unsafe { GetTextExtentPoint32W(hdc, units.as_ptr(), units.len() as i32, &mut size) };
    size.cx
}

/// The fonts of one paint, in device pixels: the clock (13/600) and small text (11/400).
struct Fonts {
    clock: HFONT,
    small: HFONT,
}

impl Fonts {
    fn new(scale: f32) -> Self {
        let px = |v: f32| (v * scale).round() as i32;
        Fonts { clock: font(px(13.0), 600), small: font(px(11.0), 400) }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.clock);
            DeleteObject(self.small);
        }
    }
}

// The GTK .recording-hud box (logical px): 1 px border, 8/12 padding, a 17 px top row and
// 14 px rows below it, 4 px apart; the icon is 12 px, the top row's parts 12 px apart.
const BORDER: f32 = 1.0;
const PAD_Y: f32 = 8.0;
const PAD_X: f32 = 12.0;
const TOP_ROW: f32 = 17.0;
const ROW: f32 = 14.0;
const GAP: f32 = 4.0;
const ICON: f32 = 12.0;
const SPACE: f32 = 12.0;
const CLOCK_WIDTH: f32 = 40.0;

/// The width the top row needs: icon, clock, count and the stop key.
fn natural_width(hdc: HDC, content: &HudContent, fonts: &Fonts, scale: f32) -> i32 {
    let px = |v: f32| (v * scale).round() as i32;
    let mut width = px(2.0 * (BORDER + PAD_X) + ICON);
    unsafe {
        if !content.clock.is_empty() {
            SelectObject(hdc, fonts.clock);
            width += px(SPACE) + text_width(hdc, &content.clock).max(px(CLOCK_WIDTH));
        }
        SelectObject(hdc, fonts.small);
        if !content.count.is_empty() {
            width += px(SPACE) + text_width(hdc, &content.count).max(px(69.0));
        }
        if !content.key.is_empty() {
            width += px(SPACE) + px(10.0 + 4.0) + text_width(hdc, &content.key);
        }
    }
    width
}

fn layout(hdc: HDC, content: &HudContent, scale: f32) -> (i32, i32) {
    let px = |v: f32| (v * scale).round() as i32;
    if content.compact {
        return (px(2.0 * (BORDER + PAD_Y) + 16.0), px(2.0 * (BORDER + PAD_Y) + 16.0));
    }
    let mut height = 2.0 * (BORDER + PAD_Y) + TOP_ROW;
    if !content.stats.is_empty() {
        height += GAP + ROW;
    }
    if !content.detail.is_empty() {
        height += GAP + ROW;
    }
    let fonts = Fonts::new(scale);
    let natural = natural_width(hdc, content, &fonts, scale);
    (natural.max(px(content.width as f32)), px(height))
}

/// The mouse icon in a `size` px square, in whole pixels. Proportions follow Adwaita's
/// input-mouse (24/32 wide, 4/32 lines); widths keep the parity of `size` so the margins on
/// either side are equal.
struct MouseGeometry {
    /// Body left edge and width.
    left: i32,
    width: i32,
    /// RoundRect corner ellipse.
    corner: (i32, i32),
    /// Outline thickness.
    stroke: i32,
    /// The wheel: left, top, right, bottom.
    wheel: (i32, i32, i32, i32),
}

fn mouse_geometry(size: i32) -> MouseGeometry {
    let mut width = (size as f32 * 0.75).round() as i32;
    if (size - width) % 2 != 0 {
        width -= 1;
    }
    let stroke = (size / 8).max(1);
    let mut wheel_width = stroke;
    if (size - wheel_width) % 2 != 0 {
        wheel_width += 1;
    }
    let wheel_left = (size - wheel_width) / 2;
    let wheel_top = ((size as f32 * 0.19).round() as i32).max(stroke + 1);
    let wheel_bottom = ((size as f32 * 0.42).round() as i32).max(wheel_top + 1);
    MouseGeometry {
        left: (size - width) / 2,
        width,
        corner: (width - 1, (size as f32 * 0.6).round() as i32),
        stroke,
        wheel: (wheel_left, wheel_top, wheel_left + wheel_width, wheel_bottom),
    }
}

/// The status icon, in the 12 px (16 px when compact) square at `(x, y)`.
fn draw_icon(hdc: HDC, dot: Dot, x: i32, y: i32, size: i32) {
    let color = rgb(dot.color());
    let at = |fx: f32, fy: f32| POINT { x: x + (fx * size as f32 / 12.0).round() as i32, y: y + (fy * size as f32 / 12.0).round() as i32 };
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = CreatePen(PS_SOLID, 1, color);
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, pen);
        match dot {
            Dot::Play => {
                let points = [at(2.5, 1.0), at(11.0, 6.0), at(2.5, 11.0)];
                Polygon(hdc, points.as_ptr(), 3);
            }
            Dot::Record => {
                Ellipse(hdc, x, y, x + size, y + size);
            }
            Dot::Stopped => {
                let inset = (size as f32 * 0.17).round() as i32;
                RoundRect(hdc, x + inset, y + inset, x + size - inset, y + size - inset, size / 6, size / 6);
            }
            Dot::Done => {
                RoundRect(hdc, x, y, x + size, y + size, size / 3, size / 3);
                let check = CreatePen(PS_SOLID, (size / 6).max(2), rgb(BACKGROUND));
                SelectObject(hdc, check);
                let points = [at(3.0, 6.2), at(5.2, 8.4), at(9.2, 3.8)];
                Polyline(hdc, points.as_ptr(), 3);
                SelectObject(hdc, pen);
                DeleteObject(check);
            }
            Dot::Failed => {
                let points = [at(6.0, 0.5), at(11.8, 11.0), at(0.2, 11.0)];
                Polygon(hdc, points.as_ptr(), 3);
                let mark = CreateSolidBrush(rgb(BACKGROUND));
                let bar = RECT { left: at(5.3, 0.0).x, top: at(0.0, 4.0).y, right: at(6.8, 0.0).x, bottom: at(0.0, 7.6).y };
                FillRect(hdc, &bar, mark);
                let dot = RECT { left: at(5.3, 0.0).x, top: at(0.0, 8.6).y, right: at(6.8, 0.0).x, bottom: at(0.0, 10.0).y };
                FillRect(hdc, &dot, mark);
                DeleteObject(mark);
            }
            Dot::Mouse => {
                // input-mouse: a rounded outline with the wheel floating inside, as filled shapes
                // on whole pixels and centred, so both sides come out the same.
                let m = mouse_geometry(size);
                let left = x + m.left;
                RoundRect(hdc, left, y, left + m.width, y + size, m.corner.0, m.corner.1);
                let hole = CreateSolidBrush(rgb(BACKGROUND));
                let hole_pen = CreatePen(PS_SOLID, 1, rgb(BACKGROUND));
                SelectObject(hdc, hole);
                SelectObject(hdc, hole_pen);
                let t = m.stroke;
                let inner = ((m.corner.0 - 2 * t).max(1), (m.corner.1 - 2 * t).max(1));
                RoundRect(hdc, left + t, y + t, left + m.width - t, y + size - t, inner.0, inner.1);
                SelectObject(hdc, brush);
                SelectObject(hdc, pen);
                DeleteObject(hole);
                DeleteObject(hole_pen);
                let (wl, wt, wr, wb) = m.wheel;
                FillRect(hdc, &RECT { left: x + wl, top: y + wt, right: x + wr, bottom: y + wb }, brush);
            }
        }
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
}

/// Draw the HUD into `hdc` at `scale` (device pixels per logical pixel).
fn render(hdc: HDC, content: &HudContent, scale: f32) {
    unsafe {
        let px = |v: f32| (v * scale).round() as i32;
        let (width, height) = layout(hdc, content, scale);
        let background = CreateSolidBrush(rgb(BACKGROUND));
        let full = RECT { left: 0, top: 0, right: width, bottom: height };
        FillRect(hdc, &full, background);
        let pen = CreatePen(PS_SOLID, px(BORDER).max(1), rgb(LINE));
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        RoundRect(hdc, 0, 0, width, height, px(16.0), px(16.0));
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(pen);
        DeleteObject(background);
        SetBkMode(hdc, TRANSPARENT as i32);
        if content.compact {
            let size = px(16.0);
            draw_icon(hdc, content.dot, (width - size) / 2, (height - size) / 2, size);
            return;
        }
        let fonts = Fonts::new(scale);
        let old_font = SelectObject(hdc, fonts.small);
        let left = px(BORDER + PAD_X);
        let right = width - px(BORDER + PAD_X);
        let top = px(BORDER + PAD_Y);
        let row = px(TOP_ROW);
        let icon = px(ICON);
        draw_icon(hdc, content.dot, left, top + (row - icon) / 2, icon);
        let mut x = left + icon;
        if !content.clock.is_empty() {
            SelectObject(hdc, fonts.clock);
            SetTextColor(hdc, rgb(TEXT));
            x += px(SPACE);
            let mut rect = RECT { left: x, top, right, bottom: top + row };
            draw_text(hdc, &content.clock, &mut rect, DT_LEFT);
            x += text_width(hdc, &content.clock).max(px(CLOCK_WIDTH));
        }
        SelectObject(hdc, fonts.small);
        SetTextColor(hdc, rgb(MUTED));
        // The stop key at the right: a small square, then the key.
        let mut end = right;
        if !content.key.is_empty() {
            let key_width = text_width(hdc, &content.key);
            let mut rect = RECT { left: right - key_width, top, right, bottom: top + row };
            draw_text(hdc, &content.key, &mut rect, DT_RIGHT);
            let square = px(8.0);
            let square_left = right - key_width - px(4.0) - px(9.0);
            let square_top = top + (row - square) / 2;
            let brush = CreateSolidBrush(rgb(MUTED));
            let stop = RECT { left: square_left, top: square_top, right: square_left + square, bottom: square_top + square };
            FillRect(hdc, &stop, brush);
            DeleteObject(brush);
            end = square_left - px(SPACE);
        }
        if !content.count.is_empty() {
            x += px(SPACE);
            // Playback right-aligns its percentage; recording counts follow the clock.
            let align = if content.stats.is_empty() { DT_LEFT } else { DT_RIGHT };
            let mut rect = RECT { left: x, top, right: end.max(x), bottom: top + row };
            draw_text(hdc, &content.count, &mut rect, align | DT_END_ELLIPSIS);
        }
        let mut y = top + row;
        if !content.stats.is_empty() {
            y += px(GAP);
            let slot = (right - left) / content.stats.len() as i32;
            for (index, stat) in content.stats.iter().enumerate() {
                let start = left + slot * index as i32;
                let mut rect = RECT { left: start, top: y, right: start + slot, bottom: y + px(ROW) };
                let align = if index + 1 == content.stats.len() && index > 0 { DT_RIGHT } else { DT_LEFT };
                draw_text(hdc, stat, &mut rect, align);
            }
            y += px(ROW);
        }
        if !content.detail.is_empty() {
            y += px(GAP);
            let mut rect = RECT { left, top: y, right, bottom: y + px(ROW) };
            draw_text(hdc, &content.detail, &mut rect, DT_LEFT | DT_END_ELLIPSIS);
        }
        SelectObject(hdc, old_font);
    }
}

fn paint(hwnd: HWND, content: &HudContent) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        render(hdc, content, scale);
        EndPaint(hwnd, &ps);
    }
}

/// The HUD as 32-bit BGRA pixels at `scale`, for test snapshots.
pub fn render_pixels(content: &HudContent, scale: f32) -> (i32, i32, Vec<u8>) {
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let memory = CreateCompatibleDC(screen);
        let (width, height) = layout(memory, content, scale);
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(memory, bitmap);
        render(memory, content, scale);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        GetDIBits(memory, bitmap, 0, height as u32, pixels.as_mut_ptr() as _, &mut info, DIB_RGB_COLORS);
        SelectObject(memory, old);
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);
        (width, height, pixels)
    }
}

fn place(hwnd: HWND, content: &HudContent, anchor: (i32, i32, i32, i32)) {
    unsafe {
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let hdc = GetDC(hwnd);
        let (width, height) = layout(hdc, content, scale);
        ReleaseDC(hwnd, hdc);
        let (x, y, w, h) = anchor;
        let monitor = MonitorFromPoint(POINT { x: x + w / 2, y: y + h / 2 }, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut info);
        let (screen, work) = (info.rcMonitor, info.rcWork);
        // Below reserved bars, like the recording margins of the Python app.
        let margin = |reserved: i32| ((12.0f32).max(if reserved > 0 { reserved as f32 / scale + 8.0 } else { 0.0 }) * scale).round() as i32;
        let top = margin(work.top - screen.top);
        let right = margin(screen.right - work.right);
        SetWindowPos(hwnd, HWND_TOPMOST, screen.right - right - width, screen.top + top, width, height, SWP_NOACTIVATE);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Mutex<State>;
        if pointer.is_null() {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let shared = &*pointer;
        // Never hold the state lock across a Win32 call: SetWindowPos, ShowWindow and friends
        // send messages to this same procedure synchronously, and the lock is not reentrant, so
        // the HUD thread would deadlock and the HUD freeze on its first frame.
        match message {
            WM_PAINT => {
                let content = shared.lock().unwrap().content.clone();
                paint(hwnd, &content);
                0
            }
            WM_REFRESH => {
                let (visible, content, anchor) = {
                    let state = shared.lock().unwrap();
                    (state.visible, state.content.clone(), state.anchor)
                };
                if visible {
                    place(hwnd, &content, anchor);
                    desktops::keep_on_current(hwnd);
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    InvalidateRect(hwnd, std::ptr::null(), 1);
                } else {
                    ShowWindow(hwnd, SW_HIDE);
                }
                0
            }
            WM_SETCURSOR => {
                let clickable = shared.lock().unwrap().clickable;
                SetCursor(LoadCursorW(std::ptr::null_mut(), if clickable { IDC_HAND } else { IDC_ARROW }));
                1
            }
            WM_LBUTTONUP => {
                let callback = shared.lock().unwrap().on_click.clone();
                if let Some(callback) = callback {
                    callback();
                }
                0
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

impl Hud {
    /// A HUD on its own thread. `clickable` HUDs receive clicks; others let them through.
    pub fn new(title: &str, clickable: bool) -> Option<Self> {
        let state = Arc::new(Mutex::new(State {
            content: HudContent::default(),
            anchor: (0, 0, 1, 1),
            visible: false,
            clickable,
            on_click: None,
        }));
        let (ready_tx, ready_rx) = channel();
        let thread_state = state.clone();
        let title = title.to_string();
        std::thread::Builder::new()
            .name(format!("gfn-hud-{title}"))
            .spawn(move || unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let class = wide("GfnFlowHud");
                let wc = WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
                RegisterClassW(&wc);
                let mut style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
                if !clickable {
                    style |= WS_EX_TRANSPARENT;
                }
                let raw = Arc::into_raw(thread_state.clone()) as *const Mutex<State>;
                let hwnd = CreateWindowExW(style, class.as_ptr(), wide(&title).as_ptr(), WS_POPUP, 0, 0, 10, 10,
                                           std::ptr::null_mut(), std::ptr::null_mut(), instance, raw as _);
                if hwnd.is_null() {
                    let _ = ready_tx.send(None);
                    return;
                }
                SetLayeredWindowAttributes(hwnd, 0, 245, LWA_ALPHA);
                let round: u32 = 2; // DWMWCP_ROUND
                DwmSetWindowAttribute(hwnd, 33, &round as *const u32 as _, 4);
                let _ = ready_tx.send(Some(hwnd as usize));
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            })
            .ok()?;
        let hwnd = ready_rx.recv_timeout(Duration::from_secs(3)).ok().flatten()?;
        Some(Hud { hwnd, state })
    }

    pub fn on_click(&self, callback: impl Fn() + Send + Sync + 'static) {
        self.state.lock().unwrap().on_click = Some(Arc::new(callback));
    }

    /// Show (or update) next to the game window `anchor` = (x, y, width, height).
    pub fn show(&self, content: HudContent, anchor: (i32, i32, i32, i32)) {
        {
            let mut state = self.state.lock().unwrap();
            if state.visible && state.content == content && state.anchor == anchor {
                return;
            }
            state.content = content;
            state.anchor = anchor;
            state.visible = true;
        }
        unsafe { PostMessageW(self.hwnd as HWND, WM_REFRESH, 0, 0) };
    }

    pub fn update(&self, content: HudContent) {
        let anchor = self.state.lock().unwrap().anchor;
        if self.is_visible() {
            self.show(content, anchor);
        }
    }

    pub fn hide(&self) {
        {
            let mut state = self.state.lock().unwrap();
            if !state.visible {
                return;
            }
            state.visible = false;
        }
        unsafe { PostMessageW(self.hwnd as HWND, WM_REFRESH, 0, 0) };
    }

    pub fn is_visible(&self) -> bool {
        self.state.lock().unwrap().visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL};

    fn responsive(hud: &Hud) -> bool {
        let mut result = 0usize;
        unsafe { SendMessageTimeoutW(hud.hwnd as HWND, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 2000, &mut result) != 0 }
    }

    /// The HUD keeps painting new content: its thread must never block on its own state lock.
    #[test]
    fn hud_stays_responsive_through_updates() {
        let hud = Hud::new("HUD test", true).expect("HUD window");
        let content = |n: usize| HudContent {
            clock: format!("00:{n:02}"),
            count: format!("{n}%"),
            stats: vec![format!("# {n}/40")],
            detail: if n % 2 == 0 { "Waiting".into() } else { "Mouse click".into() },
            width: 260,
            ..HudContent::default()
        };
        hud.show(content(0), (0, 0, 800, 600));
        // Playback progress arrives in bursts: refreshes queue up while the previous one runs
        // (with its virtual-desktop COM call, whose modal loop dispatches pending messages).
        for round in 0..20 {
            for n in 1..40 {
                hud.update(content(round * 40 + n));
            }
            std::thread::sleep(Duration::from_millis(20));
            assert!(responsive(&hud), "HUD thread stopped responding in round {round}");
        }
        assert_eq!(hud.state.lock().unwrap().content, content(19 * 40 + 39));
        hud.hide();
        assert!(responsive(&hud));
    }

    fn write_png(path: &std::path::Path, width: i32, height: i32, bgra: &[u8]) {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xffff_ffffu32;
            for byte in data {
                crc ^= u32::from(*byte);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
                }
            }
            !crc
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }
        let mut raw = Vec::new();
        for row in bgra.chunks(width as usize * 4) {
            raw.push(0);
            for pixel in row.chunks(4) {
                raw.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
            }
        }
        let mut zlib = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
        for (index, block) in blocks.iter().enumerate() {
            zlib.push(u8::from(index + 1 == blocks.len()));
            let length = block.len() as u16;
            zlib.extend_from_slice(&length.to_le_bytes());
            zlib.extend_from_slice(&(!length).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for byte in &raw {
            a = (a + u32::from(*byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = Vec::new();
        header.extend_from_slice(&(width as u32).to_be_bytes());
        header.extend_from_slice(&(height as u32).to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &header);
        chunk(&mut out, b"IDAT", &zlib);
        chunk(&mut out, b"IEND", &[]);
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn mouse_icon_is_centred() {
        for size in [12, 16, 18, 21, 24, 32] {
            let m = mouse_geometry(size);
            assert_eq!(m.left, size - m.left - m.width, "body margins at {size} px");
            let (left, top, right, bottom) = m.wheel;
            assert_eq!(left, size - right, "wheel margins at {size} px");
            assert!(top > m.stroke && bottom > top, "wheel floats inside at {size} px");
        }
    }

    /// Renders sample HUDs to target/hud-snaps and compares them with tests/hud-golden, byte for
    /// byte (GDI draws the same pixels each time): `cargo test -p gfn-windows hud_snapshots --
    /// --ignored`. `GFN_UPDATE_SNAPSHOTS=1` rewrites the golden images after an intended change.
    #[test]
    #[ignore]
    fn hud_snapshots() {
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/PretendardVariable.ttf");
        assert!(use_font(&fonts), "Pretendard at {}", fonts.display());
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/hud-snaps");
        std::fs::create_dir_all(&dir).unwrap();
        let playback = |dot, count: &str, key: &str, stats: [&str; 3], detail: &str| HudContent {
            dot,
            clock: "01:15".into(),
            count: count.into(),
            key: key.into(),
            stats: stats.iter().map(|s| s.to_string()).collect(),
            detail: detail.into(),
            width: 260,
            ..HudContent::default()
        };
        let samples = [
            ("playback-wait", playback(Dot::Play, "15%", "F9", ["↻ 1/1", "# 3/13", "Σ 2/13"], "대기 중 · Daily quest")),
            ("playback-completed", playback(Dot::Done, "100%", "", ["↻ 5/5", "# 12/12", "Σ 60/60"], "완료 · Daily quest")),
            ("playback-failed", playback(Dot::Failed, "40%", "", ["↻ 1/1", "# 5/13", "Σ 4/13"], "실패 · Daily quest")),
            ("playback-cancelled", playback(Dot::Stopped, "40%", "", ["↻ 1/1", "# 5/13", "Σ 4/13"], "취소됨 · Daily quest")),
            (
                "recording-active",
                HudContent {
                    dot: Dot::Record,
                    clock: "01:15".into(),
                    count: "동작 23개".into(),
                    key: "F9".into(),
                    detail: "왼쪽 마우스 누름".into(),
                    width: 160,
                    ..HudContent::default()
                },
            ),
            (
                "afk",
                HudContent { dot: Dot::Mouse, clock: "12:04".into(), count: "자리 비움 방지 켜짐".into(), detail: "다음 입력 3분 후".into(), width: 220, ..HudContent::default() },
            ),
            ("afk-compact", HudContent { dot: Dot::Mouse, compact: true, ..HudContent::default() }),
        ];
        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hud-golden");
        let update = std::env::var_os("GFN_UPDATE_SNAPSHOTS").is_some();
        let mut changed = Vec::new();
        for (name, content) in samples {
            let (width, height, pixels) = render_pixels(&content, 1.0);
            let path = dir.join(format!("{name}.png"));
            write_png(&path, width, height, &pixels);
            let expected = golden.join(format!("{name}.png"));
            if update {
                std::fs::create_dir_all(&golden).unwrap();
                std::fs::copy(&path, &expected).unwrap();
            } else if std::fs::read(&expected).ok() != std::fs::read(&path).ok() {
                changed.push(name);
            }
        }
        assert!(changed.is_empty(), "HUDs differ from tests/hud-golden: {changed:?} (new renders in {})", dir.display());
    }
}
