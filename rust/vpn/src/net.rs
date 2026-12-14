//! Routes, sockets, HTTPS and short system commands.

use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gfn_core::{Error, Result, bail};
use serde_json::{Value, json};
use windows_sys::Win32::NetworkManagement::IpHelper::{ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex, GetBestInterface};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Networking::WinSock as ws;

use crate::profiles::is_global;
use crate::{FAILED, plain, wide};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// GFN's game servers.
pub const SPLIT_SUBNET: &str = "66.22.144.0/24";
const LIBRARY_HOST: &str = "apps.gxn.nvidia.com";
/// The control hosts the native client uses to launch a game and pick a region.
pub const CONTROL_HOSTS: [&str; 3] =
    ["prod.cloudmatchbeta.nvidiagrid.net", "ap-japan.cloudmatchbeta.nvidiagrid.net", "ap-india.cloudmatchbeta.nvidiagrid.net"];
const NO_TARGET: &str = "Could not resolve the GFN control endpoint.";

pub fn system32() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32")
}

pub fn powershell() -> PathBuf {
    system32().join(r"WindowsPowerShell\v1.0\powershell.exe")
}

/// Run a program without a window, stopping it after `limit`. Returns its output if it succeeded.
pub fn run(program: &Path, args: &[&str], limit: Duration) -> Result<String> {
    let mut child = plain(
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn(),
    )?;
    let reader = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            bytes
        })
    });
    let deadline = Instant::now() + limit;
    let status = loop {
        match plain(child.try_wait())? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("{FAILED}");
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let output = reader.and_then(|thread| thread.join().ok()).unwrap_or_default();
    match status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output).into_owned()),
        Some(code) => Err(Error::Message(format!("exit code {code}"))),
        None => bail!("{FAILED}"),
    }
}

pub fn run_powershell(command: &str, limit: Duration) -> Result<String> {
    run(&powershell(), &["-NoProfile", "-NonInteractive", "-Command", command], limit)
}

/// The interface Windows routes `address` through.
pub fn interface_for(address: Ipv4Addr) -> Result<u32> {
    let mut index = 0u32;
    if unsafe { GetBestInterface(u32::from_le_bytes(address.octets()), &mut index) } != 0 {
        bail!("No IPv4 route to the GFN control endpoint.");
    }
    Ok(index)
}

pub fn named_interface(name: &str) -> Result<u32> {
    let name = wide(name);
    unsafe {
        let mut luid = std::mem::zeroed();
        let mut index = 0u32;
        if ConvertInterfaceAliasToLuid(name.as_ptr(), &mut luid) != 0 || ConvertInterfaceLuidToIndex(&luid, &mut index) != 0 {
            bail!("The WireGuard interface is unavailable.");
        }
        Ok(index)
    }
}

/// The physical network in use: interface, adapter GUID, gateway and address.
pub fn network_identity() -> Result<Value> {
    let index = interface_for(Ipv4Addr::new(1, 1, 1, 1))?;
    let command = format!(
        // Get-NetIPConfiguration returns the same fields but takes 4 to 8 seconds.
        "$r=Get-NetRoute -InterfaceIndex {index} -DestinationPrefix 0.0.0.0/0 -ErrorAction SilentlyContinue;\
         $i=Get-NetIPAddress -InterfaceIndex {index} -AddressFamily IPv4 -ErrorAction SilentlyContinue;\
         $a=Get-NetAdapter | Where-Object ifIndex -eq {index} | Select-Object -First 1;\
         if(-not $a.HardwareInterface -or -not $r){{exit 2}};\
         [pscustomobject]@{{adapter=[string]$a.InterfaceGuid;\
         gateway=[string]$r.NextHop;\
         address=[string]$i.IPAddress}}|ConvertTo-Json -Compress"
    );
    // Normally 1 to 2 seconds, but 7 have been seen on a busy PC.
    let output = run_powershell(&command, Duration::from_secs(20))
        .map_err(|_| Error::msg("The current network could not be identified."))?;
    let mut identity: Value = serde_json::from_str(&output)?;
    identity["interface"] = json!(index);
    Ok(identity)
}

/// A host's IPv4 addresses, lowest first. Every one must be public: they become VPN routes.
fn public_addresses(host: &str) -> Option<Vec<Ipv4Addr>> {
    let found = (host, 443).to_socket_addrs().ok()?;
    checked_routes(found.filter_map(|a| if let SocketAddr::V4(v4) = a { Some(*v4.ip()) } else { None }).collect())
}

fn checked_routes(mut addresses: Vec<Ipv4Addr>) -> Option<Vec<Ipv4Addr>> {
    addresses.sort();
    addresses.dedup();
    (!addresses.is_empty() && addresses.len() <= 64 && addresses.iter().all(|a| is_global(*a))).then_some(addresses)
}

/// The single addresses of GFN's library and control hosts, routed beside the game subnet.
pub fn control_routes() -> Result<Vec<Ipv4Addr>> {
    let mut all = Vec::new();
    for host in std::iter::once(LIBRARY_HOST).chain(CONTROL_HOSTS) {
        match public_addresses(host) {
            Some(addresses) => all.extend(addresses),
            None => bail!("Could not resolve the GFN service {host}. Try connecting again."),
        }
    }
    checked_routes(all).ok_or_else(|| Error::msg("Invalid GFN library host routes."))
}

/// One current address of the main control host, used for a whole measurement.
pub fn probe_target() -> Result<Ipv4Addr> {
    public_addresses(CONTROL_HOSTS[0]).map(|a| a[0]).ok_or_else(|| Error::msg(NO_TARGET))
}

/// The time of one TCP handshake with `address`:443 in milliseconds, or None if it failed.
/// `interface` sends it through that interface whatever the routes say.
pub fn handshake(address: Ipv4Addr, interface: Option<u32>, limit: Duration) -> Option<f64> {
    unsafe {
        let mut data = std::mem::zeroed();
        if ws::WSAStartup(0x0202, &mut data) != 0 {
            return None;
        }
        let time = connect_time(address, interface, limit);
        ws::WSACleanup();
        time
    }
}

unsafe fn connect_time(address: Ipv4Addr, interface: Option<u32>, limit: Duration) -> Option<f64> {
    unsafe {
        let socket = ws::socket(i32::from(ws::AF_INET), ws::SOCK_STREAM, ws::IPPROTO_TCP);
        if socket == ws::INVALID_SOCKET {
            return None;
        }
        let connect = || -> Option<f64> {
            if let Some(index) = interface {
                let index = index.to_be_bytes();
                if ws::setsockopt(socket, ws::IPPROTO_IP, ws::IP_UNICAST_IF, index.as_ptr(), 4) != 0 {
                    return None;
                }
            }
            let mut nonblocking = 1u32;
            if ws::ioctlsocket(socket, ws::FIONBIO, &mut nonblocking) != 0 {
                return None;
            }
            let mut target: ws::SOCKADDR_IN = std::mem::zeroed();
            target.sin_family = ws::AF_INET;
            target.sin_port = 443u16.to_be();
            target.sin_addr.S_un.S_addr = u32::from_ne_bytes(address.octets());
            let started = Instant::now();
            let size = std::mem::size_of::<ws::SOCKADDR_IN>() as i32;
            if ws::connect(socket, (&raw const target).cast(), size) != 0 && ws::WSAGetLastError() != ws::WSAEWOULDBLOCK {
                return None;
            }
            let mut connected: ws::FD_SET = std::mem::zeroed();
            connected.fd_count = 1;
            connected.fd_array[0] = socket;
            let mut failed = connected;
            let timeout = ws::TIMEVAL { tv_sec: limit.as_secs() as i32, tv_usec: limit.subsec_micros() as i32 };
            // A refused connection is reported in the third set, a finished one in the second.
            let ready = ws::select(0, std::ptr::null_mut(), &mut connected, &mut failed, &timeout);
            (ready > 0 && connected.fd_count == 1 && failed.fd_count == 0).then(|| started.elapsed().as_secs_f64() * 1000.0)
        };
        let time = connect();
        ws::closesocket(socket);
        time
    }
}

struct Internet(*mut core::ffi::c_void);

impl Drop for Internet {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// GET a JSON document over HTTPS, at most 2 MB.
pub fn https_json(host: &str, path: &str) -> Result<Value> {
    plain(serde_json::from_slice(&https_get(host, path, 2_000_000)?))
}

/// The body of an HTTPS GET, up to `limit` bytes.
pub fn https_get(host: &str, path: &str, limit: usize) -> Result<Vec<u8>> {
    let handle = |raw: *mut core::ffi::c_void| if raw.is_null() { Err(Error::msg(FAILED)) } else { Ok(Internet(raw)) };
    let check = |ok: i32| if ok == 0 { Err(Error::msg(FAILED)) } else { Ok(()) };
    let (agent, host, verb, path) = (wide("MacroStudio/1.0"), wide(host), wide("GET"), wide(path));
    let mut body = Vec::new();
    unsafe {
        let session =
            handle(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0))?;
        check(WinHttpSetTimeouts(session.0, 12000, 12000, 12000, 12000))?;
        // Optional: without it the body just arrives uncompressed.
        let formats = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
        WinHttpSetOption(session.0, WINHTTP_OPTION_DECOMPRESSION, (&raw const formats).cast(), 4);
        let server = handle(WinHttpConnect(session.0, host.as_ptr(), 443, 0))?;
        let request = handle(WinHttpOpenRequest(
            server.0,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        check(WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0))?;
        check(WinHttpReceiveResponse(request.0, std::ptr::null_mut()))?;
        let (mut status, mut size) = (0u32, 4u32);
        check(WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &mut size,
            std::ptr::null_mut(),
        ))?;
        if status != 200 {
            bail!("{FAILED}");
        }
        let mut buffer = [0u8; 16384];
        loop {
            let mut count = 0u32;
            check(WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut count))?;
            if count == 0 {
                break;
            }
            body.extend_from_slice(&buffer[..count as usize]);
            if body.len() > limit {
                bail!("{FAILED}");
            }
        }
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_are_public_sorted_and_unique() {
        let ip = |text: &str| text.parse::<Ipv4Addr>().unwrap();
        assert_eq!(
            checked_routes(vec![ip("66.22.131.140"), ip("66.22.131.9"), ip("66.22.131.140")]),
            Some(vec![ip("66.22.131.9"), ip("66.22.131.140")])
        );
        assert_eq!(checked_routes(Vec::new()), None);
        assert_eq!(checked_routes(vec![ip("66.22.131.9"), ip("10.0.0.1")]), None);
        assert_eq!(checked_routes((0..65).map(|n| Ipv4Addr::new(8, 8, 8, n)).collect()), None);
    }

    #[test]
    fn commands_report_output_failure_and_timeout() {
        let cmd = system32().join("cmd.exe");
        assert_eq!(run(&cmd, &["/c", "echo hi"], Duration::from_secs(10)).unwrap().trim(), "hi");
        assert_eq!(run(&cmd, &["/c", "exit 3"], Duration::from_secs(10)).unwrap_err().to_string(), "exit code 3");
        let started = Instant::now();
        assert!(run(&system32().join("PING.EXE"), &["-n", "20", "127.0.0.1"], Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    #[ignore = "needs the internet"]
    fn live_handshakes_follow_the_chosen_interface() {
        let target = probe_target().unwrap();
        let interface = interface_for(target).unwrap();
        let limit = Duration::from_millis(1500);
        let (free, bound) = (handshake(target, None, limit), handshake(target, Some(interface), limit));
        println!("{free:?} {bound:?}");
        assert!(free.is_some() && bound.is_some());
        assert!(handshake(target, Some(99999), limit).is_none());
        assert!(handshake(Ipv4Addr::new(192, 0, 2, 1), None, Duration::from_millis(300)).is_none());
        assert!(!control_routes().unwrap().is_empty());
    }

    #[test]
    #[ignore = "needs a physical network with a gateway"]
    fn live_network_identity_is_complete_and_quick() {
        let started = Instant::now();
        let identity = network_identity().unwrap();
        println!("{:.1}s", started.elapsed().as_secs_f64());
        for key in ["adapter", "gateway", "address"] {
            assert!(identity[key].as_str().is_some_and(|value| !value.is_empty()), "{key}");
        }
    }
}
