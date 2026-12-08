//! The Windows file-open dialog for importing a WireGuard file.

use windows_sys::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW};

/// Ask for a .conf file; None when cancelled. `owner` is the popup's window handle.
pub fn open_conf(owner: isize, title: &str) -> Option<String> {
    open_file(owner, title, "WireGuard (*.conf)\0*.conf\0")
}

/// Ask for a file matching `filter` (name\0patterns\0 pairs); None when cancelled.
pub fn open_file(owner: isize, title: &str, filter: &str) -> Option<String> {
    let filter: Vec<u16> = format!("{filter}\0").encode_utf16().collect();
    let title = gfn_windows::wide(title);
    let mut buffer = vec![0u16; 1024];
    let mut request: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    request.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    request.hwndOwner = owner as _;
    request.lpstrFilter = filter.as_ptr();
    request.lpstrFile = buffer.as_mut_ptr();
    request.nMaxFile = buffer.len() as u32;
    request.lpstrTitle = title.as_ptr();
    request.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    (unsafe { GetOpenFileNameW(&mut request) } != 0).then(|| gfn_windows::from_wide(&buffer))
}
