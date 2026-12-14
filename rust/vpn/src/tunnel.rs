//! WireGuard tunnels: the managed one that carries GFN, and a short-lived one for comparing
//! servers. Each is a Windows service that wireguard.exe installs from a .conf file.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gfn_core::{Error, Result, bail};
use serde_json::Value;
use windows_sys::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, GetLastError};
use windows_sys::Win32::System::Services::*;

use crate::net::{self, SPLIT_SUBNET, interface_for, named_interface};
use crate::profiles::{Config, Store, remove};
use crate::servers::{Backend, Server};
use crate::wide;

pub const MANAGED: &str = "GFNFlow-Japan";
pub const PROBE: &str = "GFNFlow-Probe";
const RUNNING: u32 = SERVICE_RUNNING;
/// Not installed, or installed and stopped.
pub const OFF: [u32; 2] = [0, SERVICE_STOPPED];
const REFUSED: &str = "Windows did not permit the managed tunnel action.";

pub fn wireguard_exe() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into())).join(r"WireGuard\wireguard.exe")
}

struct ServiceHandle(SC_HANDLE);

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// The tunnel's service opened with `access`, or None when it is not installed.
fn open(tunnel: &str, access: u32) -> Result<Option<ServiceHandle>> {
    open_service(&format!("WireGuardTunnel${tunnel}"), access)
}

/// Whether a Windows service of this name is installed (also when it may not be queried).
pub fn service_exists(name: &str) -> bool {
    !matches!(open_service(name, SERVICE_QUERY_STATUS), Ok(None))
}

fn open_service(name: &str, access: u32) -> Result<Option<ServiceHandle>> {
    let name = wide(name);
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            bail!("Windows Service Control Manager is unavailable.");
        }
        let manager = ServiceHandle(manager);
        let service = OpenServiceW(manager.0, name.as_ptr(), access);
        if !service.is_null() {
            return Ok(Some(ServiceHandle(service)));
        }
        if GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST {
            return Ok(None);
        }
        bail!("Access to the managed WireGuard tunnel was denied.")
    }
}

/// The tunnel's service state: 4 running, 1 stopped, 0 not installed.
pub fn state(tunnel: &str) -> Result<u32> {
    let Some(service) = open(tunnel, SERVICE_QUERY_STATUS)? else { return Ok(0) };
    unsafe {
        let mut status: SERVICE_STATUS = std::mem::zeroed();
        if QueryServiceStatus(service.0, &mut status) == 0 {
            bail!("{REFUSED}");
        }
        Ok(status.dwCurrentState)
    }
}

fn stop(tunnel: &str) -> Result<()> {
    let Some(service) = open(tunnel, SERVICE_STOP)? else { return Ok(()) };
    unsafe {
        let mut status: SERVICE_STATUS = std::mem::zeroed();
        if ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) == 0 {
            bail!("{REFUSED}");
        }
    }
    Ok(())
}

/// WireGuard installs tunnels to start with Windows; GFN Flow decides that itself.
fn start_on_demand(tunnel: &str) -> Result<()> {
    let Some(service) = open(tunnel, SERVICE_CHANGE_CONFIG)? else { bail!("{REFUSED}") };
    let same = std::ptr::null();
    let changed = unsafe {
        ChangeServiceConfigW(
            service.0,
            SERVICE_NO_CHANGE,
            SERVICE_DEMAND_START,
            SERVICE_NO_CHANGE,
            same,
            same,
            std::ptr::null_mut(),
            same,
            same,
            same,
            same,
        )
    };
    if changed == 0 {
        bail!("{REFUSED}");
    }
    Ok(())
}

fn wireguard(action: &str, target: &str) -> Result<()> {
    let program = wireguard_exe();
    if !program.is_file() {
        bail!("Install WireGuard for Windows first.");
    }
    net::run(&program, &[action, target], Duration::from_secs(30))
        .map(|_| ())
        .map_err(|error| Error::Message(format!("WireGuard could not complete the tunnel action ({error}).")))
}

fn wait_state(tunnel: &str, accepted: &[u32]) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !accepted.contains(&state(tunnel)?) {
        if Instant::now() >= deadline {
            bail!("The WireGuard tunnel did not reach the expected state.");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn uninstall(tunnel: &str) -> Result<()> {
    wireguard("/uninstalltunnelservice", tunnel)?;
    wait_state(tunnel, &[0])
}

/// Write the tunnel's .conf from the active profile and start it. Only `routes` go through it.
fn install(store: &Store, tunnel: &str, routes: Vec<String>, server: Option<&Server>) -> Result<()> {
    let mut config = store.read_active()?;
    config.allowed_ips = routes;
    if let Some(server) = server {
        server.apply(&mut config);
    }
    let (address, port) = config.server()?;
    config.endpoint = format!("{address}:{port}");
    let path = store.dir.join(format!("{tunnel}.conf"));
    config.save(&path)?;
    wireguard("/installtunnelservice", &path.to_string_lossy())?;
    start_on_demand(tunnel)?;
    wait_state(tunnel, &[RUNNING])
}

/// The tunnel must be the route to GFN's control hosts and reach one of them.
fn verify(routes: &[Ipv4Addr]) -> Result<()> {
    let interface = named_interface(MANAGED)?;
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        for target in routes {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let limit = remaining.min(Duration::from_millis(1500));
            if interface_for(*target).is_ok_and(|i| i == interface) && net::handshake(*target, Some(interface), limit).is_some() {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    bail!("The VPN could not reach GeForce NOW. Check the selected WireGuard profile.")
}

pub fn connect(store: &Store) -> Result<()> {
    match state(MANAGED)? {
        RUNNING => return Ok(()),
        SERVICE_STOPPED => uninstall(MANAGED)?,
        0 => {}
        _ => bail!("The VPN tunnel is already changing state."),
    }
    let control = net::control_routes()?;
    let routes = std::iter::once(SPLIT_SUBNET.to_string()).chain(control.iter().map(|a| format!("{a}/32"))).collect();
    let result = install(store, MANAGED, routes, None).and_then(|()| verify(&control));
    if result.is_err() {
        if state(MANAGED)? != 0 {
            uninstall(MANAGED)?;
        }
        remove(&store.dir.join(format!("{MANAGED}.conf")))?;
    }
    result
}

pub fn disconnect() -> Result<()> {
    if OFF.contains(&state(MANAGED)?) {
        return Ok(());
    }
    if stop(MANAGED).is_err() {
        wireguard("/uninstalltunnelservice", MANAGED)?;
    }
    wait_state(MANAGED, &OFF)
}

/// Remove a comparison tunnel, also one that an interrupted comparison left.
pub fn remove_probe(store: &Store) -> Result<()> {
    if state(PROBE)? != 0 {
        uninstall(PROBE)?;
    }
    remove(&store.dir.join(format!("{PROBE}.conf")))
}

/// The comparison's tunnel, which routes the probed address and nothing else.
pub struct ProbeTunnel {
    store: Store,
    target: Ipv4Addr,
    baseline: u32,
    interface: u32,
    created: bool,
    /// The profile as it was, to put back if saving the winner does not finish.
    original: Option<Config>,
}

impl ProbeTunnel {
    pub fn new(store: &Store, target: Ipv4Addr) -> Self {
        ProbeTunnel { store: store.clone(), target, baseline: 0, interface: 0, created: false, original: None }
    }
}

impl Backend for ProbeTunnel {
    fn interface(&self) -> u32 {
        self.interface
    }

    fn current(&mut self) -> Result<Server> {
        let config = self.store.read_active()?;
        let (address, _) = config.server()?;
        let server = Server { hostname: config.host().into(), address, public_key: config.public_key.clone(), city: String::new(), load: 0 };
        self.original.get_or_insert(config);
        Ok(server)
    }

    fn direct_route(&mut self) -> Result<Value> {
        net::network_identity()
    }

    fn prepare(&mut self) -> Result<()> {
        if state(PROBE)? != 0 {
            bail!("A previous VPN probe tunnel still exists.");
        }
        self.baseline = interface_for(self.target)?;
        Ok(())
    }

    fn activate(&mut self, server: &Server) -> Result<()> {
        self.cleanup()?;
        self.created = true;
        install(&self.store, PROBE, vec![format!("{}/32", self.target)], Some(server))?;
        self.interface = named_interface(PROBE)?;
        // A connected VPN may route the same address. The probe must win, for its own one only.
        if self.interface != self.baseline && interface_for(self.target)? != self.interface {
            net::run_powershell(
                &format!(
                    "Set-NetIPInterface -InterfaceIndex {} -AddressFamily IPv4 -AutomaticMetric Disabled -InterfaceMetric 1 -ErrorAction Stop",
                    self.interface
                ),
                Duration::from_secs(8),
            )?;
        }
        if self.interface == self.baseline || interface_for(self.target)? != self.interface {
            bail!("The temporary VPN tunnel did not receive the test route.");
        }
        Ok(())
    }

    fn cleanup(&mut self) -> Result<()> {
        if self.created {
            remove_probe(&self.store)?;
            self.created = false;
        }
        Ok(())
    }

    fn save(&mut self, server: &Server) -> Result<()> {
        let mut config = self.store.read_active()?;
        server.apply(&mut config);
        config.save(&self.store.active_path())
    }

    fn restore(&mut self) -> Result<()> {
        match &self.original {
            Some(config) => config.save(&self.store.active_path()),
            None => Ok(()),
        }
    }
}
