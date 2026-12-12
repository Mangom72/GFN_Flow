//! The saved server comparison and the live GFN route: whether the report still describes this
//! network, and a quick latency check. The comparison itself runs in the VPN service.

use std::path::PathBuf;
use std::time::Duration;

use gfn_vpn::net::{handshake, interface_for, network_identity, probe_target};
pub use gfn_vpn::report::{direct_connection_is_fastest, latest_profile_report, load_report};
use gfn_vpn::servers::median;
use serde_json::Value;

pub fn report_path() -> PathBuf {
    gfn_windows::paths::state_dir().join("vpn-servers.json")
}

/// The report's direct measurement was made on this same network.
pub fn same_network(report: &Value) -> bool {
    network_identity().is_ok_and(|identity| {
        identity.as_object().is_some_and(|fields| fields.iter().all(|(key, value)| report["direct"][key] == *value))
    })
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
        times.extend(handshake(target, None, Duration::from_millis(1500)));
        if interface_for(target).ok()? != interface {
            return None;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    median(&times)
}
