//! Windows integration for GFN Flow.
#![cfg(windows)]
// HWND and HANDLE are opaque handles here, never dereferenced as pointers.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod background;
pub mod capture;
pub mod credentials;
pub mod desktops;
pub mod gamepad;
pub mod hotkeys;
pub mod http;
pub mod hud;
pub mod input;
pub mod paths;
pub mod recording;
pub mod single;
pub mod tray;
pub mod window;

/// A NUL-terminated UTF-16 string for Win32 calls.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Whether Windows itself is shown in Korean.
pub fn korean_windows() -> bool {
    const LANG_KOREAN: u16 = 0x12;
    unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == LANG_KOREAN }
}

/// Read a NUL-terminated UTF-16 buffer.
pub fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}
