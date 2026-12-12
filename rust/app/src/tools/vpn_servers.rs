//! VPN server test results and the live GFN route: the saved report, whether going direct is
//! fastest, the current network's identity and a quick latency check. The comparison itself
//! runs in the VPN service.

use std::net::{Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gfn_core::{Result, bail};
use gfn_windows::paths;
use serde_json::{Value, json};

use super::vpn::LEGACY;

pub const CONTROL_HOST: &str = "prod.cloudmatchbeta.nvidiagrid.net";
const TARGET: &str = "66.22.144.44:443";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn report_path() -> PathBuf {
    paths::state_dir().join("vpn-servers.json")
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite())
}

/// The saved report, or `{}` when it is missing or malformed (vpn_servers.load_report).
pub fn load_report(path: &std::path::Path) -> Value {
    let valid = |report: &Value| -> Option<()> {
        let version = report["version"].as_i64()?;
        if !(version == 1 || version == 2) || number(&report["tested_at"])? <= 0.0 {
            return None;
        }
        let results = report["results"].as_array()?;
        if results.len() > 8 || (version == 2 && !report["direct"].is_object()) {
            return None;
        }
        let mut records = vec![&report["best"]];
        records.extend(results.iter());
        if version == 2 {
            records.push(&report["direct"]);
        }
        for row in records {
            let samples = number(&row["samples"])?;
            let failures = number(&row["failures"])?;
            let hostname = row["hostname"].as_str()?;
            row["city"].as_str()?;
            if hostname.is_empty() || !(samples > 0.0 && samples <= 100.0) || !(0.0..=samples).contains(&failures) {
                return None;
            }
            for key in ["latency", "variation"] {
                if !row[key].is_null() && number(&row[key]).is_none_or(|v| v < 0.0) {
                    return None;
                }
            }
        }
        Some(())
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(|report| valid(report).is_some())
        .unwrap_or_else(|| json!({}))
}

fn is_global(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_broadcast()
        || address.is_documentation()
        || address.is_unspecified()
        || address.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (18..20).contains(&b))
        || (a == 192 && b == 0 && c == 0))
}

/// Only a complete, reliable direct measurement can enable auto-disconnect.
pub fn direct_connection_is_fastest(report: &Value) -> bool {
    let check = || -> Option<bool> {
        if report["version"].as_i64()? != 2 || report["backend"] != "split" || report["method"] != "tcp-connect" {
            return Some(false);
        }
        let target = report["target"].as_str()?;
        let (host, port) = target.rsplit_once(':')?;
        let address: Ipv4Addr = host.parse().ok()?;
        if port != "443" || !is_global(address) || (target != TARGET && report["target_host"] != CONTROL_HOST) {
            return Some(false);
        }
        let direct = &report["direct"];
        let results = report["results"].as_array()?;
        if !direct.is_object() || results.iter().any(|r| !r.is_object()) {
            return Some(false);
        }
        let rows: Vec<&Value> = results.iter().filter(|r| r["kind"] == "vpn").collect();
        let valid = |row: &Value| -> bool {
            (|| -> Option<bool> {
                let samples = number(&row["samples"])?;
                let failures = number(&row["failures"])?;
                Some(
                    samples >= 8.0
                        && (0.0..=samples).contains(&failures)
                        && number(&row["latency"]).is_some_and(|v| v >= 0.0)
                        && number(&row["variation"]).is_some_and(|v| v >= 0.0),
                )
            })()
            .unwrap_or(false)
        };
        if rows.is_empty() || direct["kind"] != "direct" || !valid(direct) || number(&direct["failures"])? != 0.0 || !rows.iter().any(|r| valid(r)) {
            return Some(false);
        }
        let (dl, dv) = (number(&direct["latency"])?, number(&direct["variation"])?);
        for row in rows {
            let samples = number(&row["samples"])?;
            let failures = number(&row["failures"])?;
            if row["latency"].is_null() && failures == samples {
                continue;
            }
            if !valid(row) {
                return Some(false);
            }
            let (latency, variation) = (number(&row["latency"])?, number(&row["variation"])?);
            let direct_rank = (0.0, dl + dv, dl);
            let vpn_rank = (failures / samples, latency + variation, latency);
            if dl >= latency || direct_rank.partial_cmp(&vpn_rank)? != std::cmp::Ordering::Less {
                return Some(false);
            }
        }
        Some(true)
    };
    check().unwrap_or(false)
}

/// The newest report for the active profile's revision: a manual test or the boot comparison.
pub fn latest_profile_report(catalog: &Value, manual: &Value) -> Value {
    let active = &catalog["active"];
    if active[0] != LEGACY.0 || active[1] != LEGACY.1 {
        return json!({});
    }
    let revision = &catalog["benchmark_id"];
    [manual, &catalog["boot_report"]]
        .into_iter()
        .filter(|r| r.as_object().is_some_and(|o| !o.is_empty()) && r["profile_revision"] == *revision)
        .max_by(|a, b| number(&a["tested_at"]).partial_cmp(&number(&b["tested_at"])).unwrap_or(std::cmp::Ordering::Equal))
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// The interface Windows routes `address` through (GetBestInterface).
pub fn interface_for(address: Ipv4Addr) -> Result<u32> {
    let mut index = 0u32;
    let value = u32::from_le_bytes(address.octets());
    if unsafe { windows_sys::Win32::NetworkManagement::IpHelper::GetBestInterface(value, &mut index) } != 0 {
        bail!("No IPv4 route to the GFN control endpoint.");
    }
    Ok(index)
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
    let output = std::process::Command::new(super::hotspot::powershell())
        .args(["-NoProfile", "-NonInteractive", "-Command", &command])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        bail!("The current network could not be identified.");
    }
    let mut identity: Value = serde_json::from_slice(&output.stdout)?;
    identity["interface"] = json!(index);
    Ok(identity)
}

/// The report's direct measurement was made on this same network.
pub fn same_network(report: &Value) -> bool {
    network_identity().is_ok_and(|identity| {
        identity.as_object().is_some_and(|fields| fields.iter().all(|(key, value)| report["direct"][key] == *value))
    })
}

/// One current control-endpoint IPv4: the lowest public address of the control host.
fn probe_target() -> Result<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = (CONTROL_HOST, 443)
        .to_socket_addrs()
        .map_err(|_| gfn_core::Error::msg("Could not resolve the GFN control endpoint."))?
        .filter_map(|a| match a {
            SocketAddr::V4(v4) => Some(*v4.ip()),
            SocketAddr::V6(_) => None,
        })
        .collect();
    addresses.sort_by_key(|a| u32::from(*a));
    addresses.dedup();
    if addresses.is_empty() || addresses.len() > 64 || addresses.iter().any(|a| !is_global(*a)) {
        bail!("Could not resolve the GFN control endpoint.");
    }
    Ok(addresses[0])
}

fn round1(value: f64) -> f64 {
    f64::from(gfn_core::detection::round_half_even(value * 10.0)) / 10.0
}

/// TCP handshake time to GFN over the current route, never creating or switching a tunnel.
pub fn current_latency(cancel: &dyn Fn() -> bool) -> Option<f64> {
    let target = probe_target().ok()?;
    let interface = interface_for(target).ok()?;
    let mut times = Vec::new();
    for _ in 0..3 {
        if cancel() || interface_for(target).ok()? != interface {
            return None;
        }
        let started = Instant::now();
        if TcpStream::connect_timeout(&SocketAddr::from((target, 443)), Duration::from_millis(1500)).is_ok() {
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        if interface_for(target).ok()? != interface {
            return None;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    if times.is_empty() {
        return None;
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let middle = times.len() / 2;
    let median = if times.len() % 2 == 1 { times[middle] } else { (times[middle - 1] + times[middle]) / 2.0 };
    Some(round1(median))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, latency: f64, variation: f64, failures: u32) -> Value {
        json!({"kind": kind, "hostname": "jp1.nordvpn.com", "city": "Tokyo", "samples": 8, "failures": failures, "latency": latency, "variation": variation})
    }

    #[test]
    fn direct_fastest_needs_a_clean_win() {
        let mut report = json!({
            "version": 2, "backend": "split", "method": "tcp-connect", "target": TARGET, "tested_at": 1.0,
            "direct": row("direct", 20.0, 1.0, 0), "best": row("vpn", 30.0, 2.0, 0),
            "results": [row("vpn", 30.0, 2.0, 0), row("vpn", 35.0, 1.0, 0)],
        });
        assert!(direct_connection_is_fastest(&report));
        report["direct"]["failures"] = json!(1);
        assert!(!direct_connection_is_fastest(&report));
        report["direct"]["failures"] = json!(0);
        report["results"][0]["latency"] = json!(15.0);
        assert!(!direct_connection_is_fastest(&report));
        report["results"][0]["latency"] = json!(30.0);
        assert!(load_report_from(&report).is_object());
    }

    fn load_report_from(report: &Value) -> Value {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        std::fs::write(&path, report.to_string()).unwrap();
        let loaded = load_report(&path);
        assert_eq!(&loaded, report);
        loaded
    }

    #[test]
    fn latest_report_matches_the_revision() {
        let catalog = json!({"active": ["nord", "JP"], "benchmark_id": "r1", "boot_report": {"profile_revision": "r1", "tested_at": 5.0}});
        let manual = json!({"profile_revision": "r1", "tested_at": 9.0});
        assert_eq!(latest_profile_report(&catalog, &manual)["tested_at"], 9.0);
        let old = json!({"profile_revision": "r0", "tested_at": 9.0});
        assert_eq!(latest_profile_report(&catalog, &old)["tested_at"], 5.0);
        let other = json!({"active": ["proton", "JP"]});
        assert_eq!(latest_profile_report(&other, &manual), json!({}));
    }

    #[test]
    #[ignore = "needs a physical network with a gateway"]
    fn live_network_identity_is_complete_and_quick() {
        let started = std::time::Instant::now();
        let identity = network_identity().unwrap();
        println!("{:.1}s", started.elapsed().as_secs_f64());
        for key in ["adapter", "gateway", "address"] {
            assert!(identity[key].as_str().is_some_and(|value| !value.is_empty()), "{key}");
        }
    }
}
