//! One running daemon per session.

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;

use crate::wide;

pub struct Instance(#[allow(dead_code)] HANDLE);

// SAFETY: the mutex handle is only held, never used across threads.
unsafe impl Send for Instance {}

/// Some(guard) when this is the only instance holding `name`.
pub fn acquire(name: &str) -> Option<Instance> {
    let name = wide(&format!("Local\\{name}"));
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 1, name.as_ptr());
        if handle.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(Instance(handle))
    }
}
