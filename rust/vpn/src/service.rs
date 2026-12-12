//! The Windows service: answers the app on a named pipe and connects the VPN after a restart.
//! Only the account in `owner.sid` may open the pipe, and it can ask for nothing but the fixed
//! operations in `worker`.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects};

use crate::net::{CREATE_NO_WINDOW, system32};
use crate::profiles::FRAME_LIMIT;
use crate::worker::{BOOT_PREFERENCE, cancel_file, data_dir, failure, store};
use crate::wide;

const NAME: &str = "GFNFlowVpn";
const PIPE: &str = r"\\.\pipe\GFNFlow.Vpn.v1";
const DONE: &str = r#"{"type":"done"}"#;
const IDLE: &str = r#"{"type":"idle"}"#;
const BUSY: &str = r#"{"type":"error","message":"Another VPN action is running."}"#;
/// How long one client may take to send its request.
const REQUEST: Duration = Duration::from_secs(3);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A manual-reset event that waits together with pipe operations.
struct Event(OwnedHandle);

impl Event {
    fn new() -> std::io::Result<Event> {
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Event(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    fn set(&self) {
        unsafe { SetEvent(self.raw()) };
    }

    fn is_set(&self) -> bool {
        wait(&[self.raw()], Some(Duration::ZERO)).is_some()
    }
}

/// The index of the first signalled handle, or None after `limit`.
fn wait(handles: &[HANDLE], limit: Option<Duration>) -> Option<usize> {
    let milliseconds = limit.map_or(INFINITE, |l| l.as_millis().min(u128::from(INFINITE - 1)) as u32);
    let result = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, milliseconds) };
    (result as usize).checked_sub(WAIT_OBJECT_0 as usize).filter(|index| *index < handles.len())
}

/// One VPN action at a time.
#[derive(Default)]
struct Turn {
    taken: Mutex<bool>,
    free: Condvar,
}

struct Taken<'a>(&'a Turn);

impl Turn {
    fn take(&self, limit: Duration) -> Option<Taken<'_>> {
        let (mut taken, result) =
            self.free.wait_timeout_while(lock(&self.taken), limit, |taken| *taken).unwrap_or_else(PoisonError::into_inner);
        if result.timed_out() && *taken {
            return None;
        }
        *taken = true;
        Some(Taken(self))
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        *lock(&self.0.taken) = false;
        self.0.free.notify_one();
    }
}

#[derive(Default)]
struct Scan {
    running: bool,
    at_boot: bool,
}

impl Scan {
    /// Ask a running comparison to stop.
    fn cancel(&self) {
        if self.running {
            let _ = std::fs::write(cancel_file(), "");
        }
    }
}

struct Service {
    stopping: Event,
    /// The user connected or disconnected, so the automatic connection gives way.
    boot_interrupted: Event,
    turn: Turn,
    scan: Mutex<Scan>,
    security: Security,
}

/// The pipe's access list: this PC's system account, and reading and writing for the owner.
struct Security(PSECURITY_DESCRIPTOR);

// The descriptor is never changed after it is made, and lives as long as the process.
unsafe impl Send for Security {}
unsafe impl Sync for Security {}

impl Security {
    fn for_owner(sid: &str) -> Option<Security> {
        // A user account: S-1-5-21-… on this PC or a domain, S-1-12-1-… for Microsoft Entra.
        let user = sid.strip_prefix("S-1-5-21-").or_else(|| sid.strip_prefix("S-1-12-1-"))?;
        if user.is_empty() || !user.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return None;
        }
        // 0x12008b: read, write data and synchronize. Not the right to add pipe instances.
        let text = wide(&format!("D:P(D;;FA;;;NU)(A;;FA;;;SY)(A;;0x12008b;;;{sid})"));
        let mut descriptor = std::ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut())
        };
        (ok != 0).then_some(Security(descriptor))
    }
}

/// One client connection. Reads and writes give up after a while, so a client that stops
/// answering cannot hold the service.
struct Pipe {
    handle: OwnedHandle,
    event: Event,
}

impl Pipe {
    fn new(name: &str, security: &Security) -> std::io::Result<Pipe> {
        let name = wide(name);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.0,
            bInheritHandle: 0,
        };
        let event = Event::new()?;
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                4,
                65536,
                4096,
                0,
                &attributes,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Pipe { handle: unsafe { OwnedHandle::from_raw_handle(handle) }, event })
    }

    /// Run one overlapped operation. Returns the bytes moved, or None if it failed, took longer
    /// than `limit` or `stop` was set.
    fn finish(&self, limit: Option<Duration>, stop: Option<&Event>, start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32) -> Option<u32> {
        let handle = self.handle.as_raw_handle();
        unsafe {
            ResetEvent(self.event.raw());
            let mut overlapped: OVERLAPPED = std::mem::zeroed();
            overlapped.hEvent = self.event.raw();
            let mut count = 0;
            if start(handle, &mut overlapped) == 0 {
                match GetLastError() {
                    ERROR_IO_PENDING => {}
                    // The client came between creating the pipe and waiting for it.
                    ERROR_PIPE_CONNECTED => return Some(0),
                    _ => return None,
                }
                let mut handles = vec![self.event.raw()];
                handles.extend(stop.map(Event::raw));
                if wait(&handles, limit) != Some(0) {
                    CancelIoEx(handle, &overlapped);
                }
            }
            // Waits also after a cancel: Windows uses `overlapped` and the buffer until then.
            (GetOverlappedResult(handle, &overlapped, &mut count, 1) != 0).then_some(count)
        }
    }

    fn accept(&self, stop: &Event) -> bool {
        self.finish(None, Some(stop), |pipe, overlapped| unsafe { ConnectNamedPipe(pipe, overlapped) }).is_some()
    }

    fn read_exact(&self, bytes: &mut [u8], deadline: Instant) -> Option<()> {
        let mut offset = 0;
        while offset < bytes.len() {
            let rest = &mut bytes[offset..];
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let count = self.finish(Some(remaining), None, |pipe, overlapped| unsafe {
                ReadFile(pipe, rest.as_mut_ptr(), rest.len() as u32, std::ptr::null_mut(), overlapped)
            })?;
            if count == 0 {
                return None;
            }
            offset += count as usize;
        }
        Some(())
    }

    fn send(&self, line: &str) -> bool {
        let bytes = format!("{line}\n").into_bytes();
        let count = self.finish(Some(Duration::from_secs(4)), None, |pipe, overlapped| unsafe {
            WriteFile(pipe, bytes.as_ptr(), bytes.len() as u32, std::ptr::null_mut(), overlapped)
        });
        count == Some(bytes.len() as u32)
    }
}

/// Carry out one operation in a separate process. Progress lines go to `client`; the last other
/// line is the answer. None when the process ended without one.
fn run_worker(operation: &str, payload: Option<&[u8]>, client: Option<&Pipe>) -> Option<String> {
    let limit = Duration::from_secs(match operation {
        "b" => 240,
        "v" => 110,
        _ => 85,
    });
    let mut child = Command::new(std::env::current_exe().ok()?)
        .args(["worker", operation])
        .env("PATH", system32())
        .stdin(if payload.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    if let (Some(payload), Some(mut input)) = (payload, child.stdin.take()) {
        let _ = input.write_all(payload);
    }
    let output = child.stdout.take()?;
    let child = Arc::new(Mutex::new(child));
    let (finished, timer) = mpsc::channel::<()>();
    let overdue = child.clone();
    std::thread::spawn(move || {
        if timer.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
            let _ = lock(&overdue).kill();
        }
    });
    let (mut result, mut listener) = (None, client);
    for line in BufReader::new(output).lines().map_while(Result::ok) {
        if !line.starts_with(r#"{"type":"progress""#) {
            result = Some(line);
        } else if listener.is_some_and(|pipe| !pipe.send(&line)) {
            // The app went away: nobody is waiting for this comparison.
            let _ = std::fs::write(cancel_file(), "");
            listener = None;
        }
    }
    // The output closed, so the process is ending.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut child = lock(&child);
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => {}
            Ok(None) => {
                let _ = child.kill();
                break;
            }
            _ => break,
        }
        drop(child);
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(finished);
    result
}

/// The "boot" field of a worker's answer.
fn boot_answer(result: &Option<String>) -> String {
    let value: Value = result.as_deref().and_then(|line| serde_json::from_str(line).ok()).unwrap_or_default();
    if value["type"] != "done" {
        return "failed".into();
    }
    value["boot"].as_str().unwrap_or("").into()
}

impl Service {
    fn listen(self: Arc<Self>) {
        run_worker("x", None, None);
        if store().dir.join(BOOT_PREFERENCE).exists() {
            let service = self.clone();
            std::thread::spawn(move || service.connect_at_boot());
        }
        while !self.stopping.is_set() {
            match Pipe::new(PIPE, &self.security) {
                Ok(pipe) => {
                    if pipe.accept(&self.stopping) {
                        let service = self.clone();
                        std::thread::spawn(move || service.serve(&pipe));
                    }
                }
                // All four connections are in use.
                Err(_) => {
                    wait(&[self.stopping.raw()], Some(Duration::from_millis(100)));
                }
            }
        }
    }

    /// Stopped, or overruled by the user, within `limit`.
    fn boot_over(&self, limit: Duration) -> bool {
        wait(&[self.stopping.raw(), self.boot_interrupted.raw()], Some(limit)).is_some()
    }

    fn connect_at_boot(&self) {
        let (mut claimed, mut compare) = (false, false);
        let delays = [0, 5, 15, 30, 45];
        for (attempt, delay) in delays.into_iter().enumerate() {
            // Wait without the turn, so the user's own actions go first.
            if self.boot_over(Duration::from_secs(delay)) {
                return;
            }
            let Some(_turn) = self.turn.take(Duration::from_secs(300)) else { return };
            if self.boot_over(Duration::ZERO) {
                return;
            }
            if !claimed {
                match boot_answer(&run_worker("k", None, None)).as_str() {
                    "retry" => continue,
                    "compare" => compare = true,
                    "claimed" => {}
                    _ => return,
                }
                claimed = true;
            }
            if compare {
                let Ok(result) = self.run_scan("v", None, true) else { return };
                if boot_answer(&result) == "retry" && attempt + 1 < delays.len() {
                    continue;
                }
                compare = false;
                if self.boot_over(Duration::ZERO) {
                    return;
                }
            }
            if boot_answer(&run_worker("r", None, None)) != "retry" {
                return;
            }
        }
    }

    /// A comparison, which "c" or F10 can stop. An error means its tunnel may still be there.
    fn run_scan(&self, operation: &str, client: Option<&Pipe>, at_boot: bool) -> Result<Option<String>, ()> {
        {
            let mut scan = lock(&self.scan);
            let _ = std::fs::remove_file(cancel_file());
            *scan = Scan { running: true, at_boot };
        }
        let result = run_worker(operation, None, client);
        {
            let mut scan = lock(&self.scan);
            *scan = Scan::default();
            let _ = std::fs::remove_file(cancel_file());
        }
        if run_worker("x", None, None).as_deref() == Some(DONE) { Ok(result) } else { Err(()) }
    }

    /// Take the turn for a request. Connecting and disconnecting stop a comparison at boot;
    /// everything else is refused while another action runs.
    fn turn_for(&self, code: u8) -> Option<Taken<'_>> {
        if let Some(turn) = self.turn.take(Duration::ZERO) {
            return Some(turn);
        }
        if !matches!(code, b'0' | b'1') {
            return None;
        }
        {
            let scan = lock(&self.scan);
            if !scan.at_boot {
                return None;
            }
            self.boot_interrupted.set();
            scan.cancel();
        }
        self.turn.take(Duration::from_secs(25))
    }

    fn serve(&self, pipe: &Pipe) {
        if let Some(answer) = self.answer(pipe) {
            pipe.send(&answer);
        }
    }

    /// The last line for this client, or None when it sent no complete request.
    fn answer(&self, pipe: &Pipe) -> Option<String> {
        let deadline = Instant::now() + REQUEST;
        let mut code = [0];
        pipe.read_exact(&mut code, deadline)?;
        if self.stopping.is_set() {
            return None;
        }
        let [code] = code;
        let mut payload = None;
        match code {
            b's' => {
                let dir = store().dir;
                let ready = dir.join("gfn-jp.conf").exists() || dir.join("selected.json").exists();
                return Some(if ready { DONE.into() } else { failure() });
            }
            b'c' => {
                let scan = lock(&self.scan);
                scan.cancel();
                return Some(if scan.running { DONE } else { IDLE }.into());
            }
            b'p' => return Some(run_worker("p", None, None).unwrap_or_else(failure)),
            b'i' | b'u' | b'a' => {
                let mut length = [0; 4];
                pipe.read_exact(&mut length, deadline)?;
                let length = u32::from_le_bytes(length) as usize;
                if length == 0 || length > FRAME_LIMIT {
                    return Some(failure());
                }
                let mut bytes = vec![0; length];
                pipe.read_exact(&mut bytes, deadline)?;
                payload = Some(bytes);
            }
            b'0' | b'1' | b'b' => {}
            _ => return Some(failure()),
        }
        let Some(_turn) = self.turn_for(code) else { return Some(BUSY.into()) };
        if matches!(code, b'0' | b'1') {
            self.boot_interrupted.set();
        }
        let result = if code == b'b' {
            self.run_scan("b", Some(pipe), false).unwrap_or(None)
        } else {
            run_worker(&char::from(code).to_string(), payload.as_deref(), None)
        };
        Some(result.unwrap_or_else(failure))
    }
}

static STATUS: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
static STOPPING: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

fn report(state: u32, code: u32) {
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    status.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
    status.dwCurrentState = state;
    status.dwWin32ExitCode = code;
    if state == SERVICE_RUNNING {
        status.dwControlsAccepted = SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN;
    } else if state != SERVICE_STOPPED {
        status.dwWaitHint = 20000;
    }
    unsafe { SetServiceStatus(STATUS.load(Ordering::SeqCst), &status) };
}

unsafe extern "system" fn control(code: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 0);
            unsafe { SetEvent(STOPPING.load(Ordering::SeqCst)) };
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

fn start() -> Option<Arc<Service>> {
    let root = data_dir().parent()?.to_path_buf();
    let owner = std::fs::read_to_string(root.join("owner.sid")).ok()?;
    Some(Arc::new(Service {
        stopping: Event::new().ok()?,
        boot_interrupted: Event::new().ok()?,
        turn: Turn::default(),
        scan: Mutex::default(),
        security: Security::for_owner(owner.trim())?,
    }))
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let Some(service) = start() else {
        STATUS.store(unsafe { RegisterServiceCtrlHandlerExW(wide(NAME).as_ptr(), Some(control), std::ptr::null()) }, Ordering::SeqCst);
        return report(SERVICE_STOPPED, ERROR_INVALID_DATA);
    };
    // Before the handler exists, so a stop request always finds the event.
    STOPPING.store(service.stopping.raw(), Ordering::SeqCst);
    STATUS.store(unsafe { RegisterServiceCtrlHandlerExW(wide(NAME).as_ptr(), Some(control), std::ptr::null()) }, Ordering::SeqCst);
    let (ended, listening) = mpsc::channel::<()>();
    let listener = service.clone();
    std::thread::spawn(move || {
        listener.listen();
        drop(ended);
    });
    report(SERVICE_RUNNING, 0);
    wait(&[service.stopping.raw()], None);
    // Let a running action finish or cancel, so it cannot leave half a tunnel.
    lock(&service.scan).cancel();
    let _ = listening.recv_timeout(Duration::from_secs(4));
    let turn = service.turn.take(Duration::from_secs(12));
    report(SERVICE_STOPPED, 0);
    drop(turn);
}

pub fn run() -> i32 {
    let mut name = wide(NAME);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        eprintln!("GFNFlowVpn runs as a Windows service. Use Install-Windows-Vpn.ps1.");
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;

    fn own_sid() -> String {
        let command = "[Security.Principal.WindowsIdentity]::GetCurrent().User.Value";
        crate::net::run_powershell(command, Duration::from_secs(20)).unwrap().trim().to_string()
    }

    fn service() -> Arc<Service> {
        Arc::new(Service {
            stopping: Event::new().unwrap(),
            boot_interrupted: Event::new().unwrap(),
            turn: Turn::default(),
            scan: Mutex::default(),
            security: Security::for_owner(&own_sid()).unwrap(),
        })
    }

    /// Opens the pipe exactly as the app does.
    fn open(name: &str) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new().access_mode(0x0010_0003).security_qos_flags(0x0011_0000).open(name)
    }

    /// Sends `request` to a pipe of its own and returns the answer line.
    fn ask(service: &Arc<Service>, name: &str, request: &[u8]) -> String {
        let name = format!(r"\\.\pipe\GFNFlow.Test.{}.{name}", std::process::id());
        let pipe = Pipe::new(&name, &service.security).unwrap();
        let server = service.clone();
        let thread = std::thread::spawn(move || {
            assert!(pipe.accept(&server.stopping));
            server.serve(&pipe);
        });
        let mut client = open(&name).unwrap();
        client.write_all(request).unwrap();
        let mut answer = String::new();
        let _ = client.read_to_string(&mut answer);
        thread.join().unwrap();
        answer
    }

    #[test]
    fn only_user_accounts_can_own_the_pipe() {
        assert!(Security::for_owner("S-1-5-21-1-2-3-1001").is_some());
        assert!(Security::for_owner("S-1-12-1-1-2-3-4").is_some());
        for sid in ["", "S-1-5-18", "S-1-1-0", "S-1-5-21-", "S-1-5-21-1)(A;;FA;;;WD", "S-1-5-32-544"] {
            assert!(Security::for_owner(sid).is_none(), "{sid}");
        }
    }

    #[test]
    fn another_account_cannot_open_the_pipe() {
        let security = Security::for_owner("S-1-5-21-1-2-3-1001").unwrap();
        let name = format!(r"\\.\pipe\GFNFlow.Test.{}.denied", std::process::id());
        let _pipe = Pipe::new(&name, &security).unwrap();
        assert_eq!(open(&name).unwrap_err().raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));
    }

    #[test]
    fn requests_are_answered_with_one_line() {
        let service = service();
        assert_eq!(ask(&service, "idle", b"c"), format!("{IDLE}\n"));
        assert_eq!(ask(&service, "unknown", b"?"), format!("{}\n", failure()));
        assert_eq!(ask(&service, "empty", b"i\0\0\0\0"), format!("{}\n", failure()));
        assert_eq!(ask(&service, "large", b"i\x01\x80\0\0"), format!("{}\n", failure()));
        let _turn = service.turn.take(Duration::ZERO).unwrap();
        assert_eq!(ask(&service, "busy", b"1"), format!("{BUSY}\n"));
        assert_eq!(ask(&service, "busy2", b"u\x02\0\0\0{}"), format!("{BUSY}\n"));
    }

    #[test]
    fn a_client_that_stops_sending_is_dropped() {
        let service = service();
        let started = Instant::now();
        assert_eq!(ask(&service, "slow", b"i\x05\0\0\0{"), "");
        assert!((2..10).contains(&started.elapsed().as_secs()));
    }

    #[test]
    fn stopping_ends_the_wait_for_a_client() {
        let service = service();
        let pipe = Pipe::new(&format!(r"\\.\pipe\GFNFlow.Test.{}.stop", std::process::id()), &service.security).unwrap();
        service.stopping.set();
        assert!(!pipe.accept(&service.stopping));
    }

    #[test]
    fn one_action_at_a_time() {
        let service = service();
        let turn = service.turn_for(b'b').unwrap();
        assert!(service.turn_for(b'1').is_none());
        assert!(!service.boot_interrupted.is_set());
        drop(turn);
        assert!(service.turn_for(b'1').is_some());
        assert!(service.turn_for(b'0').is_some());
    }

    #[test]
    fn worker_answers_are_read() {
        let answer = |line: &str| boot_answer(&Some(line.to_string()));
        assert_eq!(answer(r#"{"type":"done","boot":"compare"}"#), "compare");
        assert_eq!(answer(DONE), "");
        assert_eq!((answer(BUSY).as_str(), boot_answer(&None).as_str()), ("failed", "failed"));
    }
}
