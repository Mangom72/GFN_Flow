//! The VPN toggle: a client of the installed GFN Flow VPN service (GFNFlowVpn), which runs
//! WireGuard with the privileges this app lacks. Same broker protocol as the Python app: one
//! request byte on the named pipe, then one JSON line back.

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gfn_core::{Result, bail};
use gfn_windows::wide;
use serde_json::Value;
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SERVICE_STATUS,
};

const PIPE: &str = r"\\.\pipe\GFNFlow.Vpn.v1";
const LIMIT: u64 = 256 * 1024;
const TUNNEL: &str = "WireGuardTunnel$GFNFlow-Japan";
const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const ERROR_PIPE_BUSY: i32 = 231;

static TOGGLING: AtomicBool = AtomicBool::new(false);

fn wireguard() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()))
        .join("WireGuard")
        .join("wireguard.exe")
}

fn open_pipe() -> std::io::Result<std::fs::File> {
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
            .open(PIPE)
    };
    match open() {
        Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
            std::thread::sleep(Duration::from_millis(200));
            open()
        }
        other => other,
    }
}

/// Send one request byte and read the service's answer.
fn command(op: u8) -> Result<Value> {
    let mut pipe = match open_pipe() {
        Ok(pipe) => pipe,
        Err(error) => bail!(
            "The GFN Flow VPN service is unavailable (Windows error {}).",
            error.raw_os_error().unwrap_or(0)
        ),
    };
    if pipe.write(&[op])? != 1 {
        bail!("The VPN service did not receive the request.");
    }
    let mut line = Vec::new();
    BufReader::new((&mut pipe).take(LIMIT)).read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n") {
        bail!("The VPN service did not complete the request.");
    }
    let event: Value = serde_json::from_slice(&line)?;
    if event["type"] == "error" {
        bail!("{}", event["message"].as_str().unwrap_or("The VPN service reported an error."));
    }
    Ok(event)
}

fn ready() -> bool {
    command(b's').is_ok_and(|event| event["type"] == "done")
}

/// The managed tunnel's service state: 4 running, 1 stopped, 0 not installed.
fn tunnel_state() -> Option<u32> {
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), 1);
        if scm.is_null() {
            return None;
        }
        let name = wide(TUNNEL);
        let service = OpenServiceW(scm, name.as_ptr(), 4);
        let state = if service.is_null() {
            (windows_sys::Win32::Foundation::GetLastError() == 1060).then_some(0)
        } else {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            let ok = QueryServiceStatus(service, &mut status) != 0;
            CloseServiceHandle(service);
            ok.then_some(status.dwCurrentState)
        };
        CloseServiceHandle(scm);
        state
    }
}

/// Connected, disconnected, or None when the service cannot say.
pub fn status() -> Option<bool> {
    if !ready() {
        return None;
    }
    match tunnel_state()? {
        4 => Some(true),
        0 | 1 if wireguard().is_file() => Some(false),
        _ => None,
    }
}

pub fn set_connected(connected: bool) -> Result<()> {
    let event = command(if connected { b'1' } else { b'0' })?;
    if event["type"] != "done" {
        bail!("The VPN service did not complete the request.");
    }
    Ok(())
}

/// Switch to the opposite of the fresh status. False when another toggle is in flight.
pub fn toggle() -> Result<bool> {
    if TOGGLING.swap(true, Ordering::SeqCst) {
        return Ok(false);
    }
    let result = (|| {
        let Some(connected) = status() else {
            bail!("VPN status unavailable. Try again shortly.");
        };
        set_connected(!connected)?;
        Ok(true)
    })();
    TOGGLING.store(false, Ordering::SeqCst);
    result
}
