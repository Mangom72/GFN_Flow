//! The VPN toggle: a client of the installed GFN Flow VPN service (GFNFlowVpn), which runs
//! WireGuard with the privileges this app lacks. One request byte on
//! the named pipe, then one JSON line back.

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gfn_core::{Result, bail};
use gfn_vpn::profiles::FRAME_LIMIT;
pub use gfn_vpn::profiles::{COUNTRIES, FILE_LIMIT, LEGACY, PROVIDERS, country_name, provider};
use gfn_vpn::tunnel::{self, MANAGED, OFF};
use serde_json::Value;

const PIPE: &str = r"\\.\pipe\GFNFlow.Vpn.v1";
const LIMIT: u64 = 256 * 1024;
const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const ERROR_PIPE_BUSY: i32 = 231;

static TOGGLING: AtomicBool = AtomicBool::new(false);
static SCANNING: AtomicBool = AtomicBool::new(false);
/// Serializes profile changes and connection changes.
pub static OPERATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn open_pipe() -> std::io::Result<std::fs::File> {
    let open = || {
        // Exactly the rights the service grants its owner: read, write data and synchronize.
        // GENERIC_WRITE would also ask for attribute and EA writes and be denied.
        OpenOptions::new()
            .access_mode(0x0010_0003)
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

/// JSON with every non-ASCII character escaped.
fn ascii_json(value: &Value) -> String {
    let text = value.to_string();
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// Open the pipe and send one request: the op byte, then an optional length-prefixed JSON body.
fn connect(op: u8, payload: Option<&Value>) -> Result<std::fs::File> {
    let mut frame = vec![op];
    if let Some(payload) = payload {
        let data = ascii_json(payload);
        if data.len() > FRAME_LIMIT {
            bail!("The WireGuard file is too large.");
        }
        frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
        frame.extend_from_slice(data.as_bytes());
    }
    let mut pipe = match open_pipe() {
        Ok(pipe) => pipe,
        Err(error) => bail!(
            "The GFN Flow VPN service is unavailable (Windows error {}).",
            error.raw_os_error().unwrap_or(0)
        ),
    };
    if pipe.write(&frame)? != frame.len() {
        bail!("The VPN service did not receive the request.");
    }
    Ok(pipe)
}

/// One JSON event line; an error event becomes an error.
fn receive(reader: &mut impl BufRead) -> Result<Value> {
    let mut line = Vec::new();
    reader.take(LIMIT).read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n") {
        bail!("The VPN service did not complete the request.");
    }
    let event: Value = serde_json::from_slice(&line)?;
    if event["type"] == "error" {
        bail!("{}", event["message"].as_str().unwrap_or("The VPN service reported an error."));
    }
    Ok(event)
}

/// Send one request byte and read the service's answer.
fn command(op: u8) -> Result<Value> {
    let pipe = connect(op, None)?;
    receive(&mut BufReader::new(pipe))
}

/// Profile operations: p catalog, i import, u use, a boot preferences. Returns the catalog.
pub fn profiles(op: u8, payload: Option<&Value>) -> Result<Value> {
    let _guard = (op != b'p').then(|| OPERATION.lock().unwrap_or_else(|p| p.into_inner()));
    let pipe = connect(op, payload)?;
    let event = receive(&mut BufReader::new(pipe))?;
    if event["type"] != "done" {
        bail!("The VPN service did not complete the request.");
    }
    Ok(event)
}

pub enum Scan {
    Report(Value),
    Cancelled,
}

/// The server comparison, with the VPN off while it runs. The probe tunnel uses the profile's own
/// address (NordVPN gives every profile 10.5.0.2) and Windows refuses that address on a second
/// live tunnel, so with the VPN on the probe dies with "The object already exists".
pub fn scan(progress: impl FnMut(&Value), cancel: impl Fn() -> bool + Send + 'static) -> Result<Scan> {
    if cancel() {
        return Ok(Scan::Cancelled);
    }
    SCANNING.store(true, Ordering::SeqCst);
    let result = while_disconnected(status, set_connected, || compare(progress, cancel), Duration::from_secs(2));
    SCANNING.store(false, Ordering::SeqCst);
    result
}

/// Wait for a cancelled comparison to put the VPN back, so quitting cannot leave it off.
pub fn wait_for_scan(limit: Duration) {
    let deadline = Instant::now() + limit;
    while SCANNING.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Run `work` with the VPN off. A VPN that was on is connected again however `work` ends; one that
/// was off stays off.
fn while_disconnected<T>(
    status: impl Fn() -> Option<bool>,
    set: impl Fn(bool) -> Result<()>,
    work: impl FnOnce() -> Result<T>,
    retry: Duration,
) -> Result<T> {
    if status() != Some(true) {
        return work();
    }
    let result = set(false).and_then(|()| work());
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(retry);
        }
        if set(true).is_ok() {
            return result;
        }
    }
    bail!("Could not restore the previous VPN connection.")
}

/// One comparison by the service. A watcher asks it to cancel when `cancel` returns true.
fn compare(mut progress: impl FnMut(&Value), cancel: impl Fn() -> bool + Send + 'static) -> Result<Scan> {
    if cancel() {
        return Ok(Scan::Cancelled);
    }
    let pipe = connect(b'b', None)?;
    let finished = std::sync::Arc::new(AtomicBool::new(false));
    let watcher = {
        let finished = finished.clone();
        std::thread::spawn(move || {
            while !finished.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(150));
                if !finished.load(Ordering::SeqCst) && cancel() && command(b'c').is_ok_and(|e| e["type"] == "done") {
                    return;
                }
            }
        })
    };
    let mut reader = BufReader::new(pipe);
    let result = (|| loop {
        let event = receive(&mut reader)?;
        match event["type"].as_str() {
            Some("progress") => progress(&event["values"]),
            Some("done") => {
                let report = event["report"].clone();
                gfn_core::library::atomic_write(&super::vpn_servers::report_path(), &report)?;
                return Ok(Scan::Report(report));
            }
            Some("cancelled") => return Ok(Scan::Cancelled),
            _ => bail!("The VPN service returned an invalid result."),
        }
    })();
    finished.store(true, Ordering::SeqCst);
    let _ = watcher.join();
    result
}

fn ready() -> bool {
    command(b's').is_ok_and(|event| event["type"] == "done")
}

/// Whether the optional VPN service is set up on this PC.
pub fn installed() -> bool {
    tunnel::service_exists("GFNFlowVpn")
}

/// Connected, disconnected, or None when the service cannot say.
pub fn status() -> Option<bool> {
    if !ready() {
        return None;
    }
    match tunnel::state(MANAGED).ok()? {
        4 => Some(true),
        state if OFF.contains(&state) && tunnel::wireguard_exe().is_file() => Some(false),
        _ => None,
    }
}

pub fn set_connected(connected: bool) -> Result<()> {
    let _guard = OPERATION.lock().unwrap_or_else(|p| p.into_inner());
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

#[cfg(test)]
mod tests {
    use super::*;
    use gfn_core::Error;
    use std::cell::{Cell, RefCell};

    /// Runs a comparison against a pretend VPN. Returns the outcome, the calls and the final state.
    fn run(on: bool, failed_connects: u32, work: Result<u8>) -> (Result<u8>, Vec<&'static str>, bool) {
        let (vpn, failures, calls) = (Cell::new(on), Cell::new(failed_connects), RefCell::new(Vec::new()));
        let result = while_disconnected(
            || Some(vpn.get()),
            |connect| {
                calls.borrow_mut().push(if connect { "on" } else { "off" });
                if connect && failures.get() > 0 {
                    failures.set(failures.get() - 1);
                    bail!("busy");
                }
                vpn.set(connect);
                Ok(())
            },
            || {
                assert!(!vpn.get(), "the probe tunnel cannot share the VPN's address");
                calls.borrow_mut().push("compare");
                work
            },
            Duration::ZERO,
        );
        (result, calls.into_inner(), vpn.get())
    }

    #[test]
    fn comparison_runs_with_the_vpn_off_and_restores_it() {
        let (result, calls, on) = run(true, 0, Ok(1));
        assert_eq!((result.unwrap(), calls, on), (1, vec!["off", "compare", "on"], true));
        let (result, _, on) = run(true, 0, Err(Error::msg("failed")));
        assert_eq!((result.unwrap_err().to_string().as_str(), on), ("failed", true));
        let (result, _, on) = run(true, 2, Ok(1));
        assert!(result.is_ok() && on);
        let (result, calls, on) = run(false, 0, Ok(1));
        assert_eq!((result.unwrap(), calls, on), (1, vec!["compare"], false));
    }

    #[test]
    fn a_vpn_that_stays_off_is_reported() {
        let (result, calls, on) = run(true, 3, Ok(1));
        assert_eq!(result.unwrap_err().to_string(), "Could not restore the previous VPN connection.");
        assert_eq!((calls, on), (vec!["off", "compare", "on", "on", "on"], false));
    }

    /// Against the installed service: start a comparison with the VPN on, cancel it after two VPN
    /// servers (nothing is saved), and check the VPN came back.
    #[test]
    #[ignore = "briefly disconnects the real VPN"]
    fn live_comparison_with_the_vpn_on() {
        assert_eq!(status(), Some(true), "connect the VPN first");
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (seen, flag) = (RefCell::new(Vec::new()), stop.clone());
        let started = Instant::now();
        let result = scan(
            |values| {
                println!("{:5.1}s {} {}/{}", started.elapsed().as_secs_f64(), values[0], values[1], values[2]);
                *seen.borrow_mut() = values[4].as_array().cloned().unwrap_or_default();
                if seen.borrow().len() >= 3 {
                    stop.store(true, Ordering::SeqCst);
                }
            },
            move || flag.load(Ordering::SeqCst),
        );
        for row in seen.borrow().iter() {
            println!("{} failures={} latency={} error={}", row["kind"], row["failures"], row["latency"], row["error"]);
        }
        assert!(matches!(result, Ok(Scan::Cancelled)), "{:?}", result.err().map(|e| e.to_string()));
        assert!(seen.borrow().len() >= 3);
        println!("{:5.1}s done", started.elapsed().as_secs_f64());
        assert_eq!(status(), Some(true));
    }
}
