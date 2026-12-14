//! Experimental playback that leaves the real pointer alone: clicks, wheel turns and keys are
//! posted to the GFN window as window messages instead of going through SendInput. The window
//! does not need to be in front, so the mouse stays free for other work while a macro runs.
//!
//! Whether a GFN stream acts on posted messages is up to the GFN client: one that reads raw
//! device input ignores them. Settings > Experimental > Background input turns this on.

use std::sync::Mutex;
use std::thread::sleep;
use std::time::Duration;

use gfn_core::detection::Window;
use gfn_core::runner::Device;
use gfn_core::{Error, Result};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPDISABLED, CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT, ChildWindowFromPointEx, IsIconic, IsWindow, PostMessageW,
    WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::input::{CLICK_DELAY_MS, TEXT_GAP_MS, key_packet};
use crate::window::as_window;

const MK_LBUTTON: usize = 0x01;
const MK_RBUTTON: usize = 0x02;
const MK_MBUTTON: usize = 0x10;
const MK_XBUTTON1: usize = 0x20;
const MK_XBUTTON2: usize = 0x40;
const VK_MENU: u16 = 0x12;
const VK_LMENU: u16 = 0xa4;
const VK_RMENU: u16 = 0xa5;

struct Pointer {
    /// Last pointer position, in screen pixels.
    at: (i32, i32),
    /// MK_* flags of the buttons held now.
    buttons: usize,
}

/// Plays into one window by posting messages to it.
pub struct BackgroundDevice {
    hwnd: usize,
    pointer: Mutex<Pointer>,
}

/// Client coordinates packed into an LPARAM, as mouse messages carry them.
fn pack(x: i32, y: i32) -> isize {
    ((x as u16 as u32) | ((y as u16 as u32) << 16)) as i32 as isize
}

/// A key message's LPARAM: repeat count 1, the scan code, the extended flag and, on release,
/// the previous-state and transition bits.
pub fn key_lparam(scan: u16, extended: bool, down: bool) -> isize {
    let mut value: u32 = 1 | ((scan as u32 & 0xff) << 16);
    if extended {
        value |= 1 << 24;
    }
    if !down {
        value |= (1 << 30) | (1 << 31);
    }
    value as i32 as isize
}

fn button_messages(button: u8) -> Result<(u32, u32, usize, usize)> {
    Ok(match button {
        0 => (WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON, 0),
        1 => (WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON, 0),
        2 => (WM_MBUTTONDOWN, WM_MBUTTONUP, MK_MBUTTON, 0),
        3 => (WM_XBUTTONDOWN, WM_XBUTTONUP, MK_XBUTTON1, 1),
        4 => (WM_XBUTTONDOWN, WM_XBUTTONUP, MK_XBUTTON2, 2),
        _ => return Err(Error::msg("This mouse button is unavailable on Windows.")),
    })
}

impl BackgroundDevice {
    pub fn new(hwnd: HWND) -> Self {
        BackgroundDevice { hwnd: hwnd as usize, pointer: Mutex::new(Pointer { at: (0, 0), buttons: 0 }) }
    }

    fn top(&self) -> Result<HWND> {
        let hwnd = self.hwnd as HWND;
        if unsafe { IsWindow(hwnd) } == 0 {
            return Err(Error::msg("The GFN window closed, so input stopped."));
        }
        if unsafe { IsIconic(hwnd) } != 0 {
            return Err(Error::msg("The GFN window is minimized, so input stopped. Keep it open while a macro runs."));
        }
        Ok(hwnd)
    }

    /// The deepest visible child under a screen point (the stream's view), and the point in
    /// its client coordinates.
    fn target(&self, x: i32, y: i32) -> Result<(HWND, i32, i32)> {
        let mut hwnd = self.top()?;
        loop {
            let mut point = POINT { x, y };
            unsafe { ScreenToClient(hwnd, &mut point) };
            let child =
                unsafe { ChildWindowFromPointEx(hwnd, point, CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT) };
            if child.is_null() || child == hwnd {
                return Ok((hwnd, point.x, point.y));
            }
            hwnd = child;
        }
    }

    fn post(&self, hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> Result<()> {
        if unsafe { PostMessageW(hwnd, message, wparam, lparam) } == 0 {
            return Err(Error::msg("Windows rejected macro input."));
        }
        Ok(())
    }

    fn key(&self, code: u16, down: bool) -> Result<()> {
        let packet = key_packet(code, down)?;
        let ki = unsafe { packet.Anonymous.ki };
        let extended = ki.dwFlags & KEYEVENTF_EXTENDEDKEY != 0;
        let (vk, scan) = if ki.wVk != 0 {
            (ki.wVk, unsafe { MapVirtualKeyW(ki.wVk as u32, MAPVK_VK_TO_VSC) } as u16)
        } else {
            let full = ki.wScan as u32 | if extended { 0xe000 } else { 0 };
            (unsafe { MapVirtualKeyW(full, MAPVK_VSC_TO_VK_EX) } as u16, ki.wScan)
        };
        debug_assert_eq!(ki.dwFlags & KEYEVENTF_KEYUP == 0, down);
        let system = matches!(vk, VK_MENU | VK_LMENU | VK_RMENU);
        let message = match (down, system) {
            (true, false) => WM_KEYDOWN,
            (false, false) => WM_KEYUP,
            (true, true) => WM_SYSKEYDOWN,
            (false, true) => WM_SYSKEYUP,
        };
        let at = self.pointer.lock().unwrap().at;
        let (hwnd, _, _) = self.target(at.0, at.1)?;
        self.post(hwnd, message, vk as usize, key_lparam(scan, extended, down))
    }
}

impl Device for BackgroundDevice {
    /// The target window, wherever focus is: playback checks that it is still the game.
    fn active_window(&self) -> Result<Window> {
        Ok(as_window(self.top()?))
    }

    fn keys(&self, events: &[(u16, bool)], delay_ms: u64) -> Result<()> {
        for (code, down) in events {
            self.key(*code, *down)?;
            if delay_ms > 0 {
                sleep(Duration::from_millis(delay_ms));
            }
        }
        Ok(())
    }

    fn button(&self, button: u8, pressed: bool) -> Result<()> {
        let (down, up, flag, x_button) = button_messages(button)?;
        let (at, buttons) = {
            let mut pointer = self.pointer.lock().unwrap();
            if pressed {
                pointer.buttons |= flag;
            } else {
                pointer.buttons &= !flag;
            }
            (pointer.at, pointer.buttons)
        };
        let (hwnd, x, y) = self.target(at.0, at.1)?;
        let wparam = buttons | (x_button << 16);
        self.post(hwnd, if pressed { down } else { up }, wparam, pack(x, y))
    }

    fn wheel(&self, dx: i32, dy: i32) -> Result<()> {
        let (at, buttons) = {
            let pointer = self.pointer.lock().unwrap();
            (pointer.at, pointer.buttons)
        };
        let (hwnd, _, _) = self.target(at.0, at.1)?;
        // Wheel messages carry screen coordinates.
        let screen = pack(at.0, at.1);
        if dx != 0 {
            self.post(hwnd, WM_MOUSEHWHEEL, buttons | (((dx * 120) as i16 as u16 as usize) << 16), screen)?;
        }
        if dy != 0 {
            self.post(hwnd, WM_MOUSEWHEEL, buttons | (((dy * 120) as i16 as u16 as usize) << 16), screen)?;
        }
        Ok(())
    }

    fn pointer_to(&self, x: i32, y: i32) -> Result<()> {
        let buttons = {
            let mut pointer = self.pointer.lock().unwrap();
            pointer.at = (x, y);
            pointer.buttons
        };
        let (hwnd, cx, cy) = self.target(x, y)?;
        self.post(hwnd, WM_MOUSEMOVE, buttons, pack(cx, cy))
    }

    fn type_text(&self, text: &str, delay_ms: i64) -> Result<()> {
        let at = self.pointer.lock().unwrap().at;
        let (hwnd, _, _) = self.target(at.0, at.1)?;
        let gap = if delay_ms > 0 { delay_ms as u64 } else { TEXT_GAP_MS };
        for unit in text.encode_utf16() {
            self.post(hwnd, WM_CHAR, unit as usize, 1)?;
            sleep(Duration::from_millis(gap));
        }
        Ok(())
    }

    fn click_delay_ms(&self) -> u64 {
        CLICK_DELAY_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_points_pack_like_makelparam() {
        assert_eq!(pack(10, 20), (20 << 16) | 10);
        // Negative client coordinates keep their 16-bit form.
        assert_eq!(pack(-1, 0) & 0xffff, 0xffff);
    }

    #[test]
    fn key_messages_carry_scan_code_and_state() {
        assert_eq!(key_lparam(0x1e, false, true), 0x001e_0001);
        assert_eq!(key_lparam(0x48, true, true), 0x0148_0001);
        assert_eq!(key_lparam(0x1e, false, false) as u32, 0xc01e_0001);
    }

    /// Plays into a window of its own (never shown, never focused) and reads back the
    /// messages it was sent; the real pointer must not move.
    #[test]
    fn plays_into_a_window_without_moving_the_pointer() {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, WNDCLASSW, WS_POPUP,
        };

        unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        let class = crate::wide("GfnFlowBackgroundTest");
        let hwnd = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
            RegisterClassW(&wc);
            CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_POPUP, 100, 120, 400, 300, std::ptr::null_mut(),
                            std::ptr::null_mut(), instance, std::ptr::null())
        };
        assert!(!hwnd.is_null());
        let before = crate::input::cursor_position().ok();

        let device = BackgroundDevice::new(hwnd);
        device.pointer_to(150, 170).unwrap();
        device.button(0, true).unwrap();
        device.button(0, false).unwrap();
        device.wheel(0, -1).unwrap();
        device.keys(&[(gfn_core::keys::A, true), (gfn_core::keys::A, false)], 0).unwrap();
        device.type_text("hi", 1).unwrap();

        let mut seen = Vec::new();
        let mut message: MSG = unsafe { std::mem::zeroed() };
        while unsafe { PeekMessageW(&mut message, hwnd, 0, 0, PM_REMOVE) } != 0 {
            seen.push((message.message, message.wParam, message.lParam));
        }
        unsafe { DestroyWindow(hwnd) };

        let at = pack(50, 50); // (150, 170) on screen is (50, 50) in the client area
        assert_eq!(seen[0], (WM_MOUSEMOVE, 0, at));
        assert_eq!(seen[1], (WM_LBUTTONDOWN, MK_LBUTTON, at));
        assert_eq!(seen[2], (WM_LBUTTONUP, 0, at));
        assert_eq!(seen[3], (WM_MOUSEWHEEL, (-120i16 as u16 as usize) << 16, pack(150, 170)));
        assert_eq!(seen[4], (WM_KEYDOWN, 0x41, key_lparam(0x1e, false, true)));
        assert_eq!(seen[5], (WM_KEYUP, 0x41, key_lparam(0x1e, false, false)));
        assert_eq!(seen[6], (WM_CHAR, 'h' as usize, 1));
        assert_eq!(seen[7], (WM_CHAR, 'i' as usize, 1));
        assert_eq!(seen.len(), 8);
        assert_eq!(crate::input::cursor_position().ok(), before);
    }
}
