//! Notification-area icon with a native popup menu. The menu closes on any outside click or
//! Esc and opens at the pointer on its monitor, like every other tray menu.

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gfn_core::{Error, Result};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, GetCursorPos,
    GetMessageW, GetSystemMetrics, HICON, IDI_APPLICATION, LoadIconW, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    MSG, PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_MENUDROPALIGNMENT, SetForegroundWindow,
    SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    WS_POPUP, PostQuitMessage, DestroyWindow,
};

use crate::wide;

const WM_TRAY: u32 = WM_APP + 2;
const WM_TOOLTIP: u32 = WM_APP + 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub id: String,
    pub label: String,
    pub shortcut: String,
    pub checked: bool,
    pub enabled: bool,
    pub default: bool,
}

impl MenuItem {
    pub fn new(id: &str, label: impl Into<String>) -> Self {
        MenuItem { id: id.into(), label: label.into(), shortcut: String::new(), checked: false, enabled: true, default: false }
    }

    pub fn separator() -> Self {
        MenuItem::new("", "")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    /// Left click on the icon.
    Activate,
    /// The menu item with this id was chosen.
    Chosen(String),
}

type Sink = Box<dyn Fn(TrayEvent) + Send + Sync>;

struct TrayState {
    sink: Sink,
    menu: Arc<Mutex<Vec<MenuItem>>>,
    tooltip: Arc<Mutex<String>>,
    taskbar_created: u32,
    icon: HICON,
}

// SAFETY: the icon handle is only used from the tray thread after creation.
unsafe impl Send for TrayState {}
unsafe impl Sync for TrayState {}

static STATE: OnceLock<TrayState> = OnceLock::new();

pub struct Tray {
    hwnd: usize,
    pub menu: Arc<Mutex<Vec<MenuItem>>>,
    tooltip: Arc<Mutex<String>>,
}

fn icon_data(hwnd: HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = icon;
    for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *slot = unit;
    }
    data
}

fn show_menu(hwnd: HWND, items: &[MenuItem]) -> Option<String> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for (index, item) in items.iter().enumerate() {
            if item.label.is_empty() {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                continue;
            }
            let text = if item.shortcut.is_empty() { item.label.clone() } else { format!("{}\t{}", item.label, item.shortcut) };
            let flags = MF_STRING | if item.enabled { 0 } else { MF_GRAYED } | if item.checked { MF_CHECKED } else { 0 };
            let label = wide(&text.replace('&', "&&"));
            AppendMenuW(menu, flags, index + 1, label.as_ptr());
            if item.default {
                SetMenuDefaultItem(menu, (index + 1) as u32, 0);
            }
        }
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // The menu needs a foreground owner to close on outside clicks.
        SetForegroundWindow(hwnd);
        let align = if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 { TPM_RIGHTALIGN } else { 0 };
        let chosen = TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | align,
            point.x,
            point.y,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0); // Lets the next tray click open the menu again.
        DestroyMenu(menu);
        let item = items.get((chosen as usize).checked_sub(1)?)?;
        item.enabled.then(|| item.id.clone())
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(state) = STATE.get() else { return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) } };
    match message {
        WM_TRAY => {
            match lparam as u32 {
                WM_LBUTTONUP => (state.sink)(TrayEvent::Activate),
                WM_RBUTTONUP => {
                    let items = state.menu.lock().unwrap().clone();
                    if let Some(id) = show_menu(hwnd, &items) {
                        (state.sink)(TrayEvent::Chosen(id));
                    }
                }
                _ => {}
            }
            0
        }
        WM_TOOLTIP => {
            let tip = state.tooltip.lock().unwrap().clone();
            let mut data = icon_data(hwnd, state.icon, &tip);
            data.uFlags = NIF_TIP;
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            let data = icon_data(hwnd, state.icon, "");
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
                PostQuitMessage(0);
            }
            0
        }
        _ if message == state.taskbar_created && message != 0 => {
            // Explorer restarted: add the icon again.
            let tip = state.tooltip.lock().unwrap().clone();
            unsafe { Shell_NotifyIconW(NIM_ADD, &icon_data(hwnd, state.icon, &tip)) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

impl Tray {
    /// Add the icon. `sink` runs on the tray thread.
    pub fn start(tooltip: &str, sink: impl Fn(TrayEvent) + Send + Sync + 'static) -> Result<Self> {
        let menu = Arc::new(Mutex::new(Vec::new()));
        let tip = Arc::new(Mutex::new(tooltip.to_string()));
        let (ready_tx, ready_rx) = channel();
        let (menu_thread, tip_thread) = (menu.clone(), tip.clone());
        std::thread::Builder::new()
            .name("gfn-tray".into())
            .spawn(move || unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let class = wide("GfnFlowTray");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance,
                    lpszClassName: class.as_ptr(),
                    ..std::mem::zeroed()
                };
                RegisterClassW(&wc);
                // Resource 1 is the app icon embedded by the app's build script.
                let mut icon = LoadIconW(instance, 1 as _);
                if icon.is_null() {
                    icon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
                }
                let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
                let _ = STATE.set(TrayState { sink: Box::new(sink), menu: menu_thread, tooltip: tip_thread.clone(), taskbar_created, icon });
                let hwnd = CreateWindowExW(0, class.as_ptr(), wide("GFN Flow tray").as_ptr(), WS_POPUP, 0, 0, 0, 0,
                                           std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
                if hwnd.is_null() {
                    let _ = ready_tx.send(None);
                    return;
                }
                let tip = tip_thread.lock().unwrap().clone();
                Shell_NotifyIconW(NIM_ADD, &icon_data(hwnd, icon, &tip));
                let _ = ready_tx.send(Some(hwnd as usize));
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            })
            .map_err(|e| Error::msg(e.to_string()))?;
        let hwnd = ready_rx
            .recv_timeout(Duration::from_secs(3))
            .ok()
            .flatten()
            .ok_or_else(|| Error::msg("The tray icon could not be created."))?;
        Ok(Tray { hwnd, menu, tooltip: tip })
    }

    pub fn set_menu(&self, items: Vec<MenuItem>) {
        *self.menu.lock().unwrap() = items;
    }

    pub fn set_tooltip(&self, text: &str) {
        let mut tip = self.tooltip.lock().unwrap();
        if *tip != text {
            *tip = text.to_string();
            unsafe { PostMessageW(self.hwnd as HWND, WM_TOOLTIP, 0, 0) };
        }
    }

    pub fn close(&self) {
        unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) };
    }
}
