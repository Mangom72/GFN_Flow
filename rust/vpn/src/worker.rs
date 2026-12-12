//! One request, carried out in a process of its own that the service can stop.
//!
//! p catalog · i import · u use · a startup options · 1 connect · 0 disconnect · b compare
//! k claim this boot · v compare at boot · r connect at boot · x remove a left-over probe tunnel

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gfn_core::{Error, Result, bail};
use serde_json::{Map, Value, json};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation};
use windows_sys::Win32::Security::{GetTokenInformation, IsWellKnownSid, TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid};
use windows_sys::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::profiles::{COUNTRIES, Config, FRAME_LIMIT, LEGACY, PROVIDERS, Store, atomic_text};
use crate::report::load_report;
use crate::servers::{Cancel, Progress, optimize};
use crate::tunnel::{self, MANAGED, OFF};
use crate::{FAILED, net};

pub const BOOT_PREFERENCE: &str = "boot-auto.json";
const BOOT_REPORT: &str = "boot-comparison.json";
const REVISION: &str = "nord-jp.revision";

/// Where the service keeps its files: `data` beside the program.
pub fn data_dir() -> PathBuf {
    let program = std::env::current_exe().unwrap_or_default();
    program.parent().map(|p| p.join("data")).unwrap_or_default()
}

pub fn store() -> Store {
    Store { dir: data_dir().join("MacroStudioNative").join("vpn") }
}

/// While this file exists, a running comparison must stop.
pub fn cancel_file() -> PathBuf {
    data_dir().join("cancel")
}

pub fn main(operation: &str) -> i32 {
    let result = (|| {
        if !is_local_system() {
            bail!("The VPN worker must run as its installed service.");
        }
        // Programs started from here must not hold the service's end of the output pipe.
        unsafe { SetHandleInformation(GetStdHandle(STD_OUTPUT_HANDLE), HANDLE_FLAG_INHERIT, 0) };
        let payload = if matches!(operation, "i" | "u" | "a") { read_payload()? } else { Value::Null };
        Worker { store: store(), system: &Windows }.run(operation, &payload)
    })();
    let (line, code) = match result {
        Ok(fields) => (event("done", fields), 0),
        Err(Error::Cancelled) => (json!({"type": "cancelled"}), 0),
        Err(Error::Message(message)) => (json!({"type": "error", "message": message}), 1),
    };
    send(&line);
    code
}

fn read_payload() -> Result<Value> {
    let mut bytes = Vec::new();
    crate::plain(std::io::stdin().take(FRAME_LIMIT as u64 + 1).read_to_end(&mut bytes))?;
    crate::plain(serde_json::from_slice(&bytes))
}

fn event(kind: &str, fields: Value) -> Value {
    let mut event = Map::from_iter([("type".to_string(), json!(kind))]);
    if let Value::Object(fields) = fields {
        event.extend(fields);
    }
    Value::Object(event)
}

fn send(event: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{event}").and_then(|()| out.flush());
}

fn is_local_system() -> bool {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut buffer = [0u64; 32];
        let mut size = 0;
        let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size_of_val(&buffer) as u32, &mut size) != 0;
        CloseHandle(token);
        ok && IsWellKnownSid((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid, WinLocalSystemSid) != 0
    }
}

/// Windows, as far as the operations need it. Tests replace it.
trait System {
    /// The managed tunnel's service state.
    fn state(&self) -> Result<u32>;
    fn connect(&self, store: &Store) -> Result<()>;
    fn disconnect(&self) -> Result<()>;
    fn remove_probe(&self, store: &Store) -> Result<()>;
    /// Changes with every Windows start.
    fn boot_id(&self) -> Option<String>;
    /// GFN's hosts can be looked up, so the network is ready.
    fn online(&self) -> bool;
    fn game_running(&self) -> bool;
    fn cancelled(&self) -> bool;
    fn compare(&self, store: &Store, progress: Progress, cancel: Cancel) -> Result<Value>;
}

struct Windows;

impl System for Windows {
    fn state(&self) -> Result<u32> {
        tunnel::state(MANAGED)
    }

    fn connect(&self, store: &Store) -> Result<()> {
        tunnel::connect(store)
    }

    fn disconnect(&self) -> Result<()> {
        tunnel::disconnect()
    }

    fn remove_probe(&self, store: &Store) -> Result<()> {
        tunnel::remove_probe(store)
    }

    fn boot_id(&self) -> Option<String> {
        // The same value as earlier versions saved, so an update cannot look like a restart.
        let command = "$ErrorActionPreference='Stop'; \
                       (Get-CimInstance -ClassName Win32_OperatingSystem -Property LastBootUpTime \
                       -OperationTimeoutSec 5).LastBootUpTime.ToUniversalTime().Ticks";
        let output = net::run_powershell(command, Duration::from_secs(10)).ok()?;
        let identity = output.trim();
        (!identity.is_empty() && identity.bytes().all(|b| b.is_ascii_digit())).then(|| identity.to_string())
    }

    fn online(&self) -> bool {
        net::control_routes().is_ok()
    }

    fn game_running(&self) -> bool {
        // The service runs in session 0 and cannot see windows, so look for the processes.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return true;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut found = false;
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more && !found {
                let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..length]).to_ascii_lowercase();
                found = matches!(name.as_str(), "geforcenow.exe" | "geforcenowstreamer.exe");
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            found
        }
    }

    fn cancelled(&self) -> bool {
        cancel_file().exists()
    }

    fn compare(&self, store: &Store, progress: Progress, cancel: Cancel) -> Result<Value> {
        optimize(store, progress, cancel)
    }
}

#[derive(Default)]
struct BootPreference {
    enabled: bool,
    /// The boot that already connected, or that the user took over with F10.
    handled: Option<String>,
    compare: bool,
}

struct Worker<'a> {
    store: Store,
    system: &'a dyn System,
}

impl Worker<'_> {
    fn run(&self, operation: &str, payload: &Value) -> Result<Value> {
        let nothing = json!({});
        match operation {
            "p" => Ok(self.catalog()),
            "i" => self.import(payload),
            "u" => self.select(payload),
            "a" => self.change_boot(payload),
            "k" => self.claim_boot(),
            "v" => self.compare_at_boot(),
            "r" => {
                if self.boot().enabled && self.store.active_path().is_file() && self.system.connect(&self.store).is_err() {
                    return Ok(json!({"boot": "retry"}));
                }
                Ok(nothing)
            }
            "x" => self.system.remove_probe(&self.store).map(|()| nothing),
            "1" => {
                self.take_over_boot();
                self.system.connect(&self.store).map(|()| nothing)
            }
            "0" => {
                self.take_over_boot();
                self.system.disconnect().map(|()| nothing)
            }
            "b" => {
                if !self.comparable() {
                    bail!("Server comparison is available for NordVPN Japan.");
                }
                self.system.remove_probe(&self.store)?;
                let mut progress = |values| send(&json!({"type": "progress", "values": values}));
                let mut report = self.system.compare(&self.store, &mut progress, &|| self.system.cancelled())?;
                report["profile_revision"] = json!(self.revision());
                Ok(json!({"report": report}))
            }
            _ => bail!("Unsupported VPN operation."),
        }
    }

    fn comparable(&self) -> bool {
        let (provider, country) = self.store.active();
        (provider.as_str(), country.as_str()) == LEGACY
    }

    /// Changes when the NordVPN Japan file is imported again, which makes old reports stale.
    fn revision(&self) -> Option<String> {
        std::fs::read_to_string(self.store.dir.join(REVISION)).ok()
    }

    fn boot(&self) -> BootPreference {
        let saved = || -> Option<BootPreference> {
            let text = std::fs::read_to_string(self.store.dir.join(BOOT_PREFERENCE)).ok()?;
            let value: Value = serde_json::from_str(&text).ok()?;
            let handled = match &value["handled"] {
                Value::Null => None,
                handled => Some(handled.as_str()?.to_string()),
            };
            let compare = value.get("compare").map_or(Some(false), Value::as_bool)?;
            Some(BootPreference { enabled: value["enabled"].as_bool()?, handled, compare })
        };
        saved().unwrap_or_default()
    }

    fn save_boot(&self, boot: &BootPreference) -> Result<()> {
        let value = json!({"enabled": boot.enabled, "handled": boot.handled, "compare": boot.compare});
        atomic_text(&self.store.dir.join(BOOT_PREFERENCE), &value.to_string())
    }

    fn catalog(&self) -> Value {
        let (boot, revision) = (self.boot(), self.revision());
        let mut report = if self.comparable() { load_report(&self.store.dir.join(BOOT_REPORT)) } else { json!({}) };
        if report["profile_revision"] != json!(revision) {
            report = json!({});
        }
        let exists = |provider: &str, country: &str| self.store.path(provider, country).is_ok_and(|p| p.is_file());
        let profiles: Vec<Value> = PROVIDERS
            .iter()
            .flat_map(|(provider, _, _)| COUNTRIES.iter().map(move |(country, _)| (*provider, *country)))
            .filter(|(provider, country)| exists(provider, country))
            .map(|(provider, country)| json!([provider, country]))
            .collect();
        json!({"active": self.store.active(), "benchmark_id": revision, "boot_auto": boot.enabled,
               "boot_compare": boot.compare, "boot_report": report, "profiles": profiles})
    }

    /// The provider, country and file of a request with exactly the expected fields.
    fn chosen(&self, payload: &Value, fields: usize) -> Result<(String, String, PathBuf)> {
        let text = |key: &str| payload[key].as_str();
        match (text("provider"), text("country"), payload.as_object().map(Map::len)) {
            (Some(provider), Some(country), Some(count)) if count == fields => {
                Ok((provider.into(), country.into(), self.store.path(provider, country)?))
            }
            _ => bail!("Choose a VPN provider and country."),
        }
    }

    fn off(&self) -> Result<bool> {
        Ok(OFF.contains(&self.system.state()?))
    }

    fn import(&self, payload: &Value) -> Result<Value> {
        let (provider, country, path) = self.chosen(payload, 3)?;
        if (&provider, &country) == (&self.store.active().0, &self.store.active().1) && !self.off()? {
            bail!("Disconnect the VPN before replacing the active profile.");
        }
        let config = Config::parse(payload["config"].as_str().unwrap_or(""))?;
        if (provider.as_str(), country.as_str()) == LEGACY {
            atomic_text(&self.store.dir.join(REVISION), &uuid::Uuid::new_v4().simple().to_string())?;
        }
        config.save(&path)?;
        Ok(self.catalog())
    }

    fn select(&self, payload: &Value) -> Result<Value> {
        let (provider, country, path) = self.chosen(payload, 2)?;
        if !path.is_file() {
            bail!("Import a WireGuard profile in VPN settings first.");
        }
        if (provider.clone(), country.clone()) != self.store.active() {
            if !self.off()? {
                bail!("Disconnect the VPN before changing profiles.");
            }
            atomic_text(&self.store.dir.join("selected.json"), &json!([provider, country]).to_string())?;
        }
        Ok(self.catalog())
    }

    fn change_boot(&self, payload: &Value) -> Result<Value> {
        let fields = payload.as_object().filter(|fields| fields.len() == 1);
        let mut boot = self.boot();
        if let Some(compare) = fields.and_then(|f| f.get("compare")).and_then(Value::as_bool) {
            if compare && !(boot.enabled && self.comparable() && self.store.active_path().is_file()) {
                bail!("Enable auto-connect for NordVPN Japan before choosing startup comparison.");
            }
            boot.compare = compare;
            self.save_boot(&boot)?;
        } else if let Some(enabled) = fields.and_then(|f| f.get("enabled")).and_then(Value::as_bool) {
            if enabled && !self.store.active_path().is_file() {
                bail!("Select a VPN profile before enabling auto-connect.");
            }
            if enabled != boot.enabled {
                if enabled {
                    // It starts with the next boot, even if this service restarts before that.
                    let Some(identity) = self.system.boot_id() else {
                        bail!("Could not determine when Windows restarted.");
                    };
                    boot.handled = Some(identity);
                }
                boot.enabled = enabled;
                self.save_boot(&boot)?;
            }
        } else {
            bail!("Choose whether to connect VPN after restart.");
        }
        Ok(self.catalog())
    }

    fn claim_boot(&self) -> Result<Value> {
        let mut boot = self.boot();
        if !boot.enabled || !self.store.active_path().is_file() {
            return Ok(json!({}));
        }
        let identity = self.system.boot_id();
        if identity.is_none() {
            return Ok(json!({"boot": "retry"}));
        }
        if boot.handled == identity {
            return Ok(json!({}));
        }
        // Claim before using the network, so restarting this service cannot connect again later.
        boot.handled = identity;
        self.save_boot(&boot)?;
        Ok(json!({"boot": if boot.compare && self.comparable() { "compare" } else { "claimed" }}))
    }

    /// The user chose with F10, so this boot no longer connects by itself. A problem here must
    /// never stop the user's action.
    fn take_over_boot(&self) {
        let mut boot = self.boot();
        if boot.enabled
            && let Some(identity) = self.system.boot_id()
            && boot.handled.as_ref() != Some(&identity)
        {
            boot.handled = Some(identity);
            let _ = self.save_boot(&boot);
        }
    }

    fn compare_at_boot(&self) -> Result<Value> {
        let boot = self.boot();
        if !boot.enabled || !boot.compare || !self.comparable() || !self.store.active_path().is_file() || !self.off()? {
            return Ok(json!({}));
        }
        // Stop for a starting game, and in time to connect soon after sign-in.
        let deadline = Instant::now() + Duration::from_secs(75);
        let (playing, next_look) = (Cell::new(false), RefCell::new(Instant::now()));
        let cancel = || {
            let now = Instant::now();
            if !playing.get() && now >= *next_look.borrow() {
                *next_look.borrow_mut() = now + Duration::from_secs(5);
                playing.set(self.system.game_running());
            }
            playing.get() || now >= deadline || self.system.cancelled()
        };
        if cancel() {
            return Ok(json!({}));
        }
        if !self.system.online() {
            return Ok(json!({"boot": "retry"}));
        }
        // A failed comparison must not block the normal connection.
        if let Ok(mut report) = self.system.compare(&self.store, &mut |_| {}, &cancel) {
            report["profile_revision"] = json!(self.revision());
            let _ = atomic_text(&self.store.dir.join(BOOT_REPORT), &report.to_string());
        }
        Ok(json!({}))
    }
}

/// The answer for a failure without a message.
pub fn failure() -> String {
    json!({"type": "error", "message": FAILED}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::tests::{PRIVATE, sample};
    use crate::report::latest_profile_report;

    struct Fake {
        state: Cell<u32>,
        boot: Cell<u32>,
        online: Cell<bool>,
        playing: Cell<bool>,
        failures: Cell<u32>,
        calls: RefCell<Vec<&'static str>>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake {
                state: Cell::new(0),
                boot: Cell::new(100),
                online: Cell::new(true),
                playing: Cell::new(false),
                failures: Cell::new(0),
                calls: RefCell::default(),
            }
        }
    }

    impl System for Fake {
        fn state(&self) -> Result<u32> {
            Ok(self.state.get())
        }
        fn connect(&self, _: &Store) -> Result<()> {
            self.calls.borrow_mut().push("connect");
            if self.failures.get() > 0 {
                self.failures.set(self.failures.get() - 1);
                bail!("network unavailable");
            }
            Ok(())
        }
        fn disconnect(&self) -> Result<()> {
            self.calls.borrow_mut().push("disconnect");
            Ok(())
        }
        fn remove_probe(&self, _: &Store) -> Result<()> {
            self.calls.borrow_mut().push("remove");
            Ok(())
        }
        fn boot_id(&self) -> Option<String> {
            Some(self.boot.get().to_string())
        }
        fn online(&self) -> bool {
            self.online.get()
        }
        fn game_running(&self) -> bool {
            self.playing.get()
        }
        fn cancelled(&self) -> bool {
            false
        }
        fn compare(&self, _: &Store, _: Progress, cancel: Cancel) -> Result<Value> {
            assert!(!cancel());
            self.calls.borrow_mut().push("compare");
            let row = json!({"hostname": "jp123.nordvpn.com", "city": "Tokyo", "samples": 8, "failures": 0, "latency": 20.0, "variation": 1.0});
            Ok(json!({"version": 2, "tested_at": 200.0, "best": row, "results": [row], "direct": row}))
        }
    }

    /// Runs `test` with a worker on an empty profile folder.
    fn with_worker(test: impl Fn(&Worker, &Fake)) {
        let dir = tempfile::tempdir().unwrap();
        let system = Fake::default();
        test(&Worker { store: Store { dir: dir.path().join("vpn") }, system: &system }, &system);
    }

    fn error(result: Result<Value>) -> String {
        result.err().map(|e| e.to_string()).unwrap_or_default()
    }

    fn import(worker: &Worker, provider: &str) -> Result<Value> {
        worker.run("i", &json!({"provider": provider, "country": "JP", "config": sample()}))
    }

    #[test]
    fn importing_does_not_switch_a_live_tunnel_and_the_choice_is_kept() {
        with_worker(|worker, system| {
            import(worker, "nord").unwrap();
            system.state.set(4);
            let catalog = import(worker, "proton").unwrap();
            assert_eq!(catalog["active"], json!(["nord", "JP"]));
            assert_eq!(catalog["profiles"], json!([["nord", "JP"], ["proton", "JP"]]));
            assert!(!catalog.to_string().contains(PRIVATE));
            assert!(error(import(worker, "nord")).starts_with("Disconnect"));
            let proton = json!({"provider": "proton", "country": "JP"});
            assert!(error(worker.run("u", &proton)).starts_with("Disconnect"));
            system.state.set(0);
            worker.run("u", &proton).unwrap();
            assert_eq!(worker.store.active(), ("proton".to_string(), "JP".to_string()));
            assert!(error(worker.run("b", &Value::Null)).starts_with("Server comparison is available"));
            let nord = worker.run("u", &json!({"provider": "nord", "country": "JP"})).unwrap();
            assert_eq!(nord["active"], json!(["nord", "JP"]));
            assert!(error(worker.run("u", &json!({"provider": "mullvad", "country": "JP"}))).starts_with("Import"));
            assert!(error(worker.run("i", &json!({"provider": "nord", "country": "JP", "config": "bad"}))).contains("single-server"));
        });
    }

    #[test]
    fn malformed_requests_change_nothing() {
        with_worker(|worker, _| {
            for (operation, payload) in [
                ("i", json!({"provider": "nord", "country": "JP"})),
                ("i", json!({"provider": "../nord", "country": "JP", "config": sample()})),
                ("u", json!({"provider": "nord", "country": "JP", "more": 1})),
                ("u", json!(["nord", "JP"])),
                ("a", json!({"enabled": 1})),
                ("a", json!({"enabled": true, "compare": true})),
                ("a", Value::Null),
                ("z", Value::Null),
            ] {
                assert!(worker.run(operation, &payload).is_err(), "{operation} {payload}");
            }
            assert!(!worker.store.dir.exists());
        });
    }

    #[test]
    fn a_new_import_makes_old_reports_stale() {
        with_worker(|worker, _| {
            let first = import(worker, "nord").unwrap()["benchmark_id"].clone();
            assert_eq!(first.as_str().unwrap().len(), 32);
            assert_eq!(worker.catalog()["benchmark_id"], first);
            assert_ne!(import(worker, "nord").unwrap()["benchmark_id"], first);
        });
    }

    #[test]
    fn auto_connect_waits_for_a_new_boot_and_claims_it_once() {
        with_worker(|worker, system| {
            let claim = || worker.run("k", &Value::Null).unwrap();
            assert_eq!(worker.catalog()["boot_auto"], false);
            assert!(error(worker.run("a", &json!({"enabled": true}))).starts_with("Select a VPN profile"));
            import(worker, "nord").unwrap();
            assert_eq!(worker.run("a", &json!({"enabled": true})).unwrap()["boot_auto"], true);
            assert_eq!(claim(), json!({}));
            system.boot.set(200);
            assert_eq!(claim(), json!({"boot": "claimed"}));
            assert_eq!(claim(), json!({}));
            // F10 before the automatic connection takes the boot over.
            system.boot.set(300);
            worker.run("0", &Value::Null).unwrap();
            assert_eq!(claim(), json!({}));
            assert_eq!(worker.run("a", &json!({"enabled": false})).unwrap()["boot_auto"], false);
            system.boot.set(400);
            assert_eq!(claim(), json!({}));
        });
    }

    #[test]
    fn startup_comparison_is_a_separate_choice() {
        with_worker(|worker, system| {
            import(worker, "nord").unwrap();
            assert!(error(worker.run("a", &json!({"compare": true}))).starts_with("Enable auto-connect"));
            assert_eq!(worker.run("a", &json!({"enabled": true})).unwrap()["boot_compare"], false);
            assert_eq!(worker.run("a", &json!({"compare": true})).unwrap()["boot_compare"], true);
            system.boot.set(200);
            assert_eq!(worker.run("k", &Value::Null).unwrap(), json!({"boot": "compare"}));
            assert_eq!(worker.run("a", &json!({"enabled": false})).unwrap()["boot_compare"], true);
        });
    }

    #[test]
    fn the_boot_connection_retries_and_stops_when_disabled() {
        with_worker(|worker, system| {
            import(worker, "nord").unwrap();
            worker.run("a", &json!({"enabled": true})).unwrap();
            system.failures.set(1);
            assert_eq!(worker.run("r", &Value::Null).unwrap(), json!({"boot": "retry"}));
            assert_eq!(worker.run("r", &Value::Null).unwrap(), json!({}));
            worker.run("a", &json!({"enabled": false})).unwrap();
            assert_eq!(worker.run("r", &Value::Null).unwrap(), json!({}));
            assert_eq!(*system.calls.borrow(), ["connect", "connect"]);
        });
    }

    #[test]
    fn the_boot_comparison_waits_for_the_network_and_leaves_a_live_tunnel_alone() {
        with_worker(|worker, system| {
            import(worker, "nord").unwrap();
            worker.run("a", &json!({"enabled": true})).unwrap();
            worker.run("a", &json!({"compare": true})).unwrap();
            let compare = || worker.run("v", &Value::Null).unwrap();
            system.state.set(4);
            assert_eq!(compare(), json!({}));
            system.state.set(0);
            system.playing.set(true);
            assert_eq!(compare(), json!({}));
            system.playing.set(false);
            system.online.set(false);
            assert_eq!(compare(), json!({"boot": "retry"}));
            assert!(system.calls.borrow().is_empty());
            system.online.set(true);
            assert_eq!(compare(), json!({}));
            assert_eq!(*system.calls.borrow(), ["compare"]);
            let catalog = worker.catalog();
            assert_eq!(catalog["boot_report"]["best"]["hostname"], "jp123.nordvpn.com");
            let mut manual = catalog["boot_report"].clone();
            manual["tested_at"] = json!(100.0);
            assert_eq!(latest_profile_report(&catalog, &manual)["tested_at"], 200.0);
            manual["tested_at"] = json!(300.0);
            assert_eq!(latest_profile_report(&catalog, &manual)["tested_at"], 300.0);
        });
    }

    /// Files written by the earlier Python service keep working.
    #[test]
    fn files_of_the_previous_service_are_read() {
        with_worker(|worker, system| {
            let write = |name: &str, text: &str| atomic_text(&worker.store.dir.join(name), text).unwrap();
            write("gfn-jp.conf", &sample());
            write("profiles/proton-KR.conf", &sample());
            write("selected.json", r#"["nord", "JP"]"#);
            write("boot-auto.json", r#"{"enabled": true, "handled": "100", "compare": true}"#);
            write("nord-jp.revision", "0123456789abcdef0123456789abcdef");
            let catalog = worker.catalog();
            assert_eq!(catalog["profiles"], json!([["nord", "JP"], ["proton", "KR"]]));
            assert_eq!((&catalog["boot_auto"], &catalog["boot_compare"]), (&json!(true), &json!(true)));
            assert_eq!(catalog["benchmark_id"], "0123456789abcdef0123456789abcdef");
            assert_eq!(worker.run("k", &Value::Null).unwrap(), json!({}));
            system.boot.set(101);
            assert_eq!(worker.run("k", &Value::Null).unwrap(), json!({"boot": "compare"}));
        });
    }

    #[test]
    fn only_the_installed_service_may_run_operations() {
        assert!(!is_local_system());
        assert_eq!(main("p"), 1);
    }
}
