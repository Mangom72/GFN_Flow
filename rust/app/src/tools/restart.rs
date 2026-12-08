//! Force restart GeForce NOW: connect the VPN, close every GFN window and relaunch the app.

use std::time::{Duration, Instant};

use gfn_core::{Result, bail};
use gfn_windows::window::{all_windows, gfn_process_running, hwnd_of};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

pub fn restart_gfn() -> Result<()> {
    let exe = gfn_windows::paths::gfn_dir().join("GeForceNOW.exe");
    if !exe.is_file() {
        bail!("GeForce NOW is unavailable.");
    }
    super::vpn::set_connected(true)?; // A VPN failure leaves the current GFN session alone.
    for window in all_windows(false) {
        let Some(hwnd) = hwnd_of(&window.address) else { continue };
        if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } == 0 {
            bail!("GeForce NOW could not be closed.");
        }
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    while gfn_process_running() {
        if Instant::now() >= deadline {
            bail!("GeForce NOW did not close. Restart was cancelled.");
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    std::process::Command::new(&exe).current_dir(exe.parent().unwrap_or(std::path::Path::new("."))).spawn()?;
    Ok(())
}
