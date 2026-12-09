//! Small always-on-top status windows (recording, playback, anti-AFK). They never take focus;
//! passive ones also let clicks through to the game underneath.

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect, GetMonitorInfoW, HFONT, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT, CreatePen, PS_SOLID, RoundRect, GetStockObject, NULL_BRUSH, NULL_PEN,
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
const RECORD: u32 = 0xff5c6c;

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
            Dot::Record => RECORD,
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

fn font(height: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    unsafe { CreateFontW(-height, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr()) }
}

fn draw_text(hdc: windows_sys::Win32::Graphics::Gdi::HDC, text: &str, rect: &mut RECT, flags: u32) {
    let units: Vec<u16> = text.encode_utf16().collect();
    unsafe { DrawTextW(hdc, units.as_ptr(), units.len() as i32, rect, flags | DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER) };
}

fn layout(content: &HudContent, scale: f32) -> (i32, i32) {
    let px = |v: f32| (v * scale).round() as i32;
    if content.compact {
        return (px(34.0), px(34.0));
    }
    let mut height = 12.0 + 20.0 + 12.0;
    if !content.stats.is_empty() {
        height += 18.0;
    }
    if !content.detail.is_empty() {
        height += 18.0;
    }
    (px(content.width.max(160) as f32), px(height))
}

fn paint(hwnd: HWND, content: &HudContent) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let px = |v: f32| (v * scale).round() as i32;
        let (width, height) = layout(content, scale);
        let background = CreateSolidBrush(rgb(BACKGROUND));
        let full = RECT { left: 0, top: 0, right: width, bottom: height };
        FillRect(hdc, &full, background);
        let pen = CreatePen(PS_SOLID, 1, rgb(LINE));
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        RoundRect(hdc, 0, 0, width, height, px(16.0), px(16.0));
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(pen);
        DeleteObject(background);
        SetBkMode(hdc, TRANSPARENT as i32);
        // The dot.
        let dot = CreateSolidBrush(rgb(content.dot.color()));
        let old_brush = SelectObject(hdc, dot);
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let (dot_size, dot_x, dot_y) = if content.compact {
            (px(14.0), (width - px(14.0)) / 2, (height - px(14.0)) / 2)
        } else {
            (px(10.0), px(12.0), px(12.0) + (px(20.0) - px(10.0)) / 2)
        };
        Ellipse(hdc, dot_x, dot_y, dot_x + dot_size, dot_y + dot_size);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(dot);
        if !content.compact {
            let bold = font(px(14.0), 600);
            let regular = font(px(13.0), 400);
            let small = font(px(12.0), 400);
            let old_font = SelectObject(hdc, bold);
            let top = px(12.0);
            let row = px(20.0);
            let mut x = px(30.0);
            let right = width - px(12.0);
            if !content.clock.is_empty() {
                SetTextColor(hdc, rgb(TEXT));
                let mut rect = RECT { left: x, top, right, bottom: top + row };
                draw_text(hdc, &content.clock, &mut rect, DT_LEFT);
                x += px(9.0 * content.clock.chars().count() as f32) + px(8.0);
            }
            let mut key_left = right;
            if !content.key.is_empty() {
                SelectObject(hdc, small);
                SetTextColor(hdc, rgb(MUTED));
                let label = format!("■ {}", content.key);
                key_left = right - px(8.0 * label.chars().count() as f32);
                let mut rect = RECT { left: key_left, top, right, bottom: top + row };
                draw_text(hdc, &label, &mut rect, DT_RIGHT);
            }
            if !content.count.is_empty() {
                SelectObject(hdc, regular);
                SetTextColor(hdc, rgb(MUTED));
                let mut rect = RECT { left: x, top, right: key_left - px(6.0), bottom: top + row };
                draw_text(hdc, &content.count, &mut rect, DT_LEFT | DT_END_ELLIPSIS);
            }
            let mut y = top + row;
            if !content.stats.is_empty() {
                SelectObject(hdc, small);
                SetTextColor(hdc, rgb(MUTED));
                let left = px(12.0);
                let slot = (right - left) / content.stats.len() as i32;
                for (index, stat) in content.stats.iter().enumerate() {
                    let start = left + slot * index as i32;
                    let mut rect = RECT { left: start, top: y, right: start + slot, bottom: y + px(18.0) };
                    let align = if index + 1 == content.stats.len() && index > 0 { DT_RIGHT } else { DT_LEFT };
                    draw_text(hdc, stat, &mut rect, align);
                }
                y += px(18.0);
            }
            if !content.detail.is_empty() {
                SelectObject(hdc, small);
                SetTextColor(hdc, rgb(MUTED));
                let mut rect = RECT { left: px(12.0), top: y, right, bottom: y + px(18.0) };
                draw_text(hdc, &content.detail, &mut rect, DT_LEFT | DT_END_ELLIPSIS);
            }
            SelectObject(hdc, old_font);
            DeleteObject(bold);
            DeleteObject(regular);
            DeleteObject(small);
        }
        EndPaint(hwnd, &ps);
    }
}

fn place(hwnd: HWND, content: &HudContent, anchor: (i32, i32, i32, i32)) {
    unsafe {
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let (width, height) = layout(content, scale);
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
}
