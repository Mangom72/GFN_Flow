//! Showing, hiding and placing the popup window from any thread. Calls are asynchronous, so the
//! controller never waits on the UI thread (which may be waiting on the shared model).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_BOTTOM, HWND_TOPMOST, IsWindowVisible, SW_HIDE, SW_SHOWNA, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SetWindowPos,
    ShowWindowAsync,
};

static HWND_VALUE: AtomicUsize = AtomicUsize::new(0);

pub fn set_handle(hwnd: usize) {
    HWND_VALUE.store(hwnd, Ordering::SeqCst);
    let round: u32 = 2; // DWMWCP_ROUND
    unsafe { DwmSetWindowAttribute(hwnd as HWND, 33, &round as *const u32 as _, 4) };
}

pub fn handle() -> Option<HWND> {
    let value = HWND_VALUE.load(Ordering::SeqCst);
    (value != 0).then_some(value as HWND)
}

pub fn is_visible() -> bool {
    handle().is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd) } != 0)
}

/// Physical rect for a logical `width` × `height` popup at the top right of the monitor under
/// the pointer, below reserved bars (the Python app's placement on Windows).
pub fn placement(width: i32, height: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut info);
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let scale = dpi_x.max(96) as f32 / 96.0;
        let (screen, work) = (info.rcMonitor, info.rcWork);
        let margin = |reserved: i32| if reserved > 0 { reserved + (8.0 * scale) as i32 } else { (12.0 * scale) as i32 };
        let (left, top) = (screen.left + margin(work.left - screen.left), screen.top + margin(work.top - screen.top));
        let (right, bottom) = (screen.right - margin(screen.right - work.right), screen.bottom - margin(screen.bottom - work.bottom));
        let w = ((width as f32 * scale) as i32).min(right - left).max(1);
        let h = ((height as f32 * scale) as i32).min(bottom - top).max(1);
        (right - w, top, w, h)
    }
}

/// Debug builds: GFN_FLOW_BEHIND shows the popup behind every other window and never takes the focus, so
/// pages can be checked with snapshots while someone uses the PC.
fn behind() -> bool {
    cfg!(debug_assertions) && std::env::var_os("GFN_FLOW_BEHIND").is_some()
}

pub fn show(width: i32, height: i32) {
    let Some(hwnd) = handle() else { return };
    let (x, y, w, h) = placement(width, height);
    if behind() {
        unsafe {
            SetWindowPos(hwnd, HWND_BOTTOM, x, y, w, h, SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            ShowWindowAsync(hwnd, SW_SHOWNA);
        }
        return;
    }
    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        ShowWindowAsync(hwnd, SW_SHOWNA);
    }
    gfn_windows::desktops::keep_on_current(hwnd);
    // Keyboard focus, so arrows and Enter work at once.
    let deadline = Instant::now() + Duration::from_millis(300);
    while unsafe { IsWindowVisible(hwnd) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    focus();
}

pub fn focus() {
    if let Some(hwnd) = handle()
        && !behind()
    {
        gfn_windows::window::bring_to_front(hwnd);
    }
}

/// Resize in place, keeping the top-right corner.
pub fn resize(width: i32, height: i32) {
    let Some(hwnd) = handle() else { return };
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return;
    }
    let (x, y, w, h) = placement(width, height);
    let order = if behind() { HWND_BOTTOM } else { HWND_TOPMOST };
    unsafe { SetWindowPos(hwnd, order, x, y, w, h, SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS) };
}

/// Hide at once from the UI thread (no waiting: the UI thread owns the window).
pub fn hide_now() {
    if let Some(hwnd) = handle()
        && unsafe { IsWindowVisible(hwnd) } != 0 {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_HIDE) };
        }
}

/// Hide, and wait briefly until Windows has done it, so focus returns to the game first.
pub fn hide() {
    let Some(hwnd) = handle() else { return };
    unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
    let deadline = Instant::now() + Duration::from_millis(300);
    while unsafe { IsWindowVisible(hwnd) } != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
}
