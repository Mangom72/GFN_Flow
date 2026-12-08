//! Windows virtual desktops through documented APIs only. IVirtualDesktopManager says which
//! desktop a window is on and moves our own windows; Explorer keeps the desktop order and the
//! current desktop in the registry; switching presses Win+Ctrl+Left/Right like the user would.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP};
use windows_sys::core::{GUID, HRESULT};

use crate::input::{emit, keyboard};
use crate::wide;

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";
const CLSID_MANAGER: GUID = GUID::from_u128(0xaa509086_5ca9_4c25_8f95_589d3c07b48a);
const IID_MANAGER: GUID = GUID::from_u128(0xa5cd92ff_29be_454c_8d04_d82879fb3f1b);

#[repr(C)]
struct ManagerVtbl {
    query_interface: usize,
    add_ref: usize,
    release: usize,
    is_on_current: unsafe extern "system" fn(*mut c_void, HWND, *mut i32) -> HRESULT,
    get_desktop_id: unsafe extern "system" fn(*mut c_void, HWND, *mut GUID) -> HRESULT,
    move_to_desktop: unsafe extern "system" fn(*mut c_void, HWND, *const GUID) -> HRESULT,
}

struct Manager(*mut c_void);

// SAFETY: the manager is used for quick queries; COM marshals calls as needed.
unsafe impl Send for Manager {}
unsafe impl Sync for Manager {}

impl Manager {
    fn vtbl(&self) -> &ManagerVtbl {
        unsafe { &**(self.0 as *const *const ManagerVtbl) }
    }
}

/// Created on first use on a thread that initializes COM itself.
fn manager() -> Option<&'static Manager> {
    static MANAGER: OnceLock<Option<Manager>> = OnceLock::new();
    MANAGER
        .get_or_init(|| unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let mut pointer: *mut c_void = std::ptr::null_mut();
            let result = CoCreateInstance(&CLSID_MANAGER, std::ptr::null_mut(), CLSCTX_ALL, &IID_MANAGER, &mut pointer);
            (result >= 0 && !pointer.is_null()).then(|| Manager(pointer))
        })
        .as_ref()
}

fn guid_bytes(guid: &GUID) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[..4].copy_from_slice(&guid.data1.to_le_bytes());
    bytes[4..6].copy_from_slice(&guid.data2.to_le_bytes());
    bytes[6..8].copy_from_slice(&guid.data3.to_le_bytes());
    bytes[8..].copy_from_slice(&guid.data4);
    bytes
}

fn guid_from(bytes: &[u8]) -> GUID {
    GUID {
        data1: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
        data2: u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
        data3: u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
        data4: bytes[8..16].try_into().unwrap(),
    }
}

fn read_binary(value: &str) -> Option<Vec<u8>> {
    let key = wide(KEY);
    let name = wide(value);
    let mut size = 0u32;
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) != 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), data.as_mut_ptr() as _, &mut size) != 0 {
            return None;
        }
        data.truncate(size as usize);
        Some(data)
    }
}

/// Desktop ids in their order, as raw GUID bytes.
pub fn desktop_ids() -> Vec<[u8; 16]> {
    read_binary("VirtualDesktopIDs")
        .map(|data| data.chunks_exact(16).map(|c| c.try_into().unwrap()).collect())
        .unwrap_or_default()
}

pub fn current_desktop() -> Option<[u8; 16]> {
    read_binary("CurrentVirtualDesktop").filter(|d| d.len() == 16).map(|d| d[..16].try_into().unwrap())
}

/// True when `hwnd` is on the desktop being shown, or when that cannot be told.
pub fn on_current(hwnd: HWND) -> bool {
    let Some(manager) = manager() else { return true };
    let mut result = 1;
    unsafe {
        if (manager.vtbl().is_on_current)(manager.0, hwnd, &mut result) < 0 {
            return true;
        }
    }
    result != 0
}

pub fn desktop_of(hwnd: HWND) -> Option<[u8; 16]> {
    let manager = manager()?;
    let mut guid = GUID::from_u128(0);
    unsafe {
        if (manager.vtbl().get_desktop_id)(manager.0, hwnd, &mut guid) < 0 {
            return None;
        }
    }
    let bytes = guid_bytes(&guid);
    (bytes != [0; 16]).then_some(bytes)
}

/// Desktops to move right (positive) or left (negative) to show `desktop`.
pub fn distance_to(desktop: Option<[u8; 16]>) -> Option<i32> {
    let order = desktop_ids();
    let here = current_desktop()?;
    let target = order.iter().position(|d| Some(*d) == desktop)?;
    let current = order.iter().position(|d| *d == here)?;
    Some(target as i32 - current as i32)
}

/// Press Win+Ctrl+Right/Left once per desktop.
pub fn switch_by(steps: i32) -> gfn_core::Result<()> {
    const VK_CONTROL: u16 = 0x11;
    const VK_LWIN: u16 = 0x5b;
    let arrow: u16 = if steps > 0 { 0x27 } else { 0x25 };
    let mut packets = vec![keyboard(VK_CONTROL, 0, 0), keyboard(VK_LWIN, 0, KEYEVENTF_EXTENDEDKEY)];
    for _ in 0..steps.abs() {
        packets.push(keyboard(arrow, 0, KEYEVENTF_EXTENDEDKEY));
        packets.push(keyboard(arrow, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP));
    }
    packets.push(keyboard(VK_LWIN, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP));
    packets.push(keyboard(VK_CONTROL, 0, KEYEVENTF_KEYUP));
    emit(&packets)
}

/// Bring one of our own windows to the desktop being shown.
pub fn keep_on_current(hwnd: HWND) -> bool {
    let Some(manager) = manager() else { return false };
    if hwnd.is_null() || on_current(hwnd) {
        return false;
    }
    let Some(here) = current_desktop() else { return false };
    let guid = guid_from(&here);
    unsafe { (manager.vtbl().move_to_desktop)(manager.0, hwnd, &guid) >= 0 }
}
