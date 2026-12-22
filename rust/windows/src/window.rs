//! Top-level windows: which one is in front, where it is, and whether it belongs to GFN.

use std::path::PathBuf;

use gfn_core::detection::Window;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::ProcessStatus::K32EnumProcesses;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetTickCount};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClientRect, GetForegroundWindow, InternalGetWindowText, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
};

use crate::{from_wide, paths};

fn gfn_images() -> [PathBuf; 2] {
    let dir = paths::gfn_dir();
    [dir.join("GeForceNOW.exe"), dir.join("GeForceNOWStreamer.exe")]
}

fn same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

pub fn process_image(pid: u32) -> Option<PathBuf> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 32768];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) != 0;
        CloseHandle(handle);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..size as usize])))
    }
}

pub fn is_gfn_image(path: &std::path::Path) -> bool {
    gfn_images().iter().any(|image| same_path(image, path))
}

/// The window behind an address, "<hwnd hex>.<pid>".
pub fn hwnd_of(address: &str) -> Option<HWND> {
    let hex = address.split('.').next()?;
    let value = usize::from_str_radix(hex, 16).ok()?;
    let hwnd = value as HWND;
    (unsafe { IsWindow(hwnd) } != 0).then_some(hwnd)
}

pub fn as_window(hwnd: HWND) -> Window {
    if hwnd.is_null() {
        return Window::default();
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let address = format!("{:x}.{pid}", hwnd as usize);
        // InternalGetWindowText never sends WM_GETTEXT, so a busy window (our own popup's
        // thread included) cannot block the caller.
        let mut title = vec![0u16; 4096];
        InternalGetWindowText(hwnd, title.as_mut_ptr(), title.len() as i32);
        let title = from_wide(&title);
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let mut origin = POINT { x: 0, y: 0 };
        if GetClientRect(hwnd, &mut rect) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
            return Window { address, title, ..Default::default() };
        }
        // Debug builds: GFN_FLOW_NO_GAMES hides GFN, so the screen check is the same while it runs.
        let hidden = cfg!(debug_assertions) && std::env::var_os("GFN_FLOW_NO_GAMES").is_some();
        // GFN_FLOW_TEST_GAME makes one window, by its title, count as a GFN game for a test drive.
        let test = cfg!(debug_assertions) && std::env::var("GFN_FLOW_TEST_GAME").is_ok_and(|t| !t.is_empty() && t == title);
        let trusted = test || !hidden && process_image(pid).is_some_and(|image| is_gfn_image(&image));
        Window {
            address,
            title,
            window_class: if trusted { "geforcenow".into() } else { String::new() },
            x: origin.x,
            y: origin.y,
            width: rect.right,
            height: rect.bottom,
        }
    }
}

pub fn foreground() -> HWND {
    unsafe { GetForegroundWindow() }
}

pub fn active_window() -> Window {
    as_window(foreground())
}

struct Collect {
    include_minimized: bool,
    windows: Vec<Window>,
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
    unsafe {
        let state = &mut *(data as *mut Collect);
        if IsWindowVisible(hwnd) != 0 && (state.include_minimized || IsIconic(hwnd) == 0) {
            let window = as_window(hwnd);
            if !window.window_class.is_empty() {
                state.windows.push(window);
            }
        }
    }
    1
}

/// Visible GFN windows (those of the trusted GFN executables).
pub fn all_windows(include_minimized: bool) -> Vec<Window> {
    let mut state = Collect { include_minimized, windows: Vec::new() };
    unsafe { EnumWindows(Some(collect), &mut state as *mut Collect as LPARAM) };
    state.windows
}

pub fn gfn_process_running() -> bool {
    let mut pids = vec![0u32; 1024];
    loop {
        let mut used = 0u32;
        let bytes = (pids.len() * 4) as u32;
        if unsafe { K32EnumProcesses(pids.as_mut_ptr(), bytes, &mut used) } == 0 {
            return false;
        }
        if used < bytes {
            return pids[..used as usize / 4]
                .iter()
                .filter(|pid| **pid != 0)
                .any(|pid| process_image(*pid).is_some_and(|image| is_gfn_image(&image)));
        }
        pids = vec![0; pids.len() * 2];
    }
}

/// The local date and time: (year, month, day, minutes after midnight).
pub fn local_time() -> (u16, u16, u16, u32) {
    let mut time = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>() };
    unsafe { GetLocalTime(&mut time) };
    (time.wYear, time.wMonth, time.wDay, u32::from(time.wHour) * 60 + u32::from(time.wMinute))
}

/// Milliseconds since the last keyboard or mouse input anywhere in this session.
pub fn input_idle_ms() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if GetLastInputInfo(&mut info) == 0 {
            return 0;
        }
        GetTickCount().wrapping_sub(info.dwTime)
    }
}

pub fn is_minimized(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd) != 0 }
}

pub fn restore(hwnd: HWND) {
    unsafe { ShowWindow(hwnd, SW_RESTORE) };
}

/// Make `hwnd` the foreground window from this background process. Windows only lets the
/// foreground thread hand over focus, so join its input queue for the call.
pub fn bring_to_front(hwnd: HWND) -> bool {
    unsafe {
        let current = GetForegroundWindow();
        if current == hwnd {
            return true;
        }
        let ours = GetCurrentThreadId();
        let theirs = if current.is_null() { 0 } else { GetWindowThreadProcessId(current, std::ptr::null_mut()) };
        let attached = theirs != 0 && theirs != ours && AttachThreadInput(ours, theirs, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if attached {
            AttachThreadInput(ours, theirs, 0);
        }
        GetForegroundWindow() == hwnd
    }
}
