//! Checks on a saved server comparison. Shared by the service and the app.

use std::net::Ipv4Addr;
use std::path::Path;

use serde_json::{Value, json};

use crate::net::CONTROL_HOSTS;
use crate::profiles::{LEGACY, is_global};

const TARGET: &str = "66.22.144.44:443";

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite())
}

/// The saved report, or `{}` when it is missing or malformed.
pub fn load_report(path: &Path) -> Value {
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

/// Only a complete, reliable direct measurement can enable auto-disconnect.
pub fn direct_connection_is_fastest(report: &Value) -> bool {
    let check = || -> Option<bool> {
        if report["version"].as_i64()? != 2 || report["backend"] != "split" || report["method"] != "tcp-connect" {
            return Some(false);
        }
        let target = report["target"].as_str()?;
        let (host, port) = target.rsplit_once(':')?;
        let address: Ipv4Addr = host.parse().ok()?;
        if port != "443" || !is_global(address) || (target != TARGET && report["target_host"] != CONTROL_HOSTS[0]) {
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
}
