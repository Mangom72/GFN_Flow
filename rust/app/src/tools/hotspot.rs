//! Mobile Hotspot on and off, through the same PowerShell script as the Python app (the WinRT
//! tethering API is simplest to reach from there).

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gfn_core::{Result, bail};

const SCRIPT: &str = include_str!("../../../../windows_hotspot.ps1");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn powershell() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
}

pub fn toggle() -> Result<()> {
    let directory = gfn_windows::paths::runtime_dir();
    std::fs::create_dir_all(&directory)?;
    let script = directory.join("windows_hotspot.ps1");
    std::fs::write(&script, SCRIPT)?;
    let mut child = Command::new(powershell())
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                bail!("Windows could not switch Mobile Hotspot.");
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            bail!("Windows could not switch Mobile Hotspot.");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
