//! The NordVPN Japan comparison: time GFN's control host directly and through a few recommended
//! servers, then keep the best server in the profile. It sends no credentials anywhere.

use std::cmp::Ordering;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gfn_core::{Error, Result, bail};
use serde_json::{Value, json};

use crate::net::{self, CONTROL_HOSTS, interface_for};
use crate::profiles::{Config, Store, is_global, is_key};
use crate::report::direct_connection_is_fastest;
use crate::tunnel::ProbeTunnel;

const SAMPLES: usize = 8;
const API: &str = "api.nordvpn.com";
const NO_SERVERS: &str = "No Japanese VPN servers are available.";
const NO_DIRECT: &str = "Direct connection could not be measured.";

pub type Cancel<'a> = &'a dyn Fn() -> bool;
pub type Progress<'a> = &'a mut dyn FnMut(Value);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub hostname: String,
    pub address: Ipv4Addr,
    pub public_key: String,
    pub city: String,
    pub load: i64,
}

impl Server {
    /// Point a NordVPN profile at this server. Its private key works on all of them.
    pub fn apply(&self, config: &mut Config) {
        config.endpoint = format!("{}:51820", self.address);
        config.public_key = self.public_key.clone();
        config.preshared_key = None;
    }

    fn row(&self) -> Value {
        json!({"kind": "vpn", "hostname": self.hostname, "address": self.address.to_string(),
               "public_key": self.public_key, "city": self.city, "load": self.load})
    }
}

/// What a comparison changes on the PC.
pub trait Backend {
    fn interface(&self) -> u32;
    fn current(&mut self) -> Result<Server>;
    fn direct_route(&mut self) -> Result<Value>;
    fn prepare(&mut self) -> Result<()>;
    fn activate(&mut self, server: &Server) -> Result<()>;
    fn cleanup(&mut self) -> Result<()>;
    fn save(&mut self, server: &Server) -> Result<()>;
    fn restore(&mut self) -> Result<()>;
}

/// An online Japanese WireGuard server, or None for anything incomplete or unexpected.
fn parse_server(row: &Value) -> Option<Server> {
    let country = &row["locations"][0]["country"];
    let technology = row["technologies"].as_array()?.iter().find(|t| t["identifier"] == "wireguard_udp")?;
    let key = technology["metadata"].as_array()?.iter().find(|m| m["name"] == "public_key")?["value"].as_str()?;
    let address: Ipv4Addr = row["station"].as_str()?.parse().ok()?;
    let hostname = row["hostname"].as_str()?;
    let number = hostname.strip_prefix("jp")?.strip_suffix(".nordvpn.com")?;
    let valid = country["code"] == "JP"
        && row["status"] == "online"
        && technology["pivot"]["status"] == "online"
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && is_key(key)
        && is_global(address);
    let server = Server {
        hostname: hostname.into(),
        address,
        public_key: key.into(),
        city: country["city"]["name"].as_str()?.into(),
        load: row["load"].as_i64()?,
    };
    valid.then_some(server)
}

fn recommendations(fetch: &dyn Fn(&str) -> Result<Value>) -> Result<Vec<Server>> {
    let none = || Error::msg(NO_SERVERS);
    let countries = fetch("countries")?;
    let japan = countries.as_array().and_then(|c| c.iter().find(|c| c["code"] == "JP")).ok_or_else(none)?;
    let id = japan["id"].as_u64().ok_or_else(none)?;
    let mut servers: Vec<Server> = Vec::new();
    let mut found = Vec::new();
    // The API ignores city filters. Coordinates work, and each answer's city is checked too.
    for city in japan["cities"].as_array().ok_or_else(none)? {
        let identifier = city["identifier"].as_str().unwrap_or("");
        if !["jp_tokyo", "jp_osaka"].contains(&identifier) {
            continue;
        }
        let latitude = city["latitude"].as_f64().ok_or_else(none)?;
        let longitude = city["longitude"].as_f64().ok_or_else(none)?;
        let rows = fetch(&format!(
            "recommendations?filters%5Bcountry_id%5D={id}\
             &filters%5Bservers_technologies%5D%5Bidentifier%5D=wireguard_udp\
             &coordinates%5Blatitude%5D={latitude}&coordinates%5Blongitude%5D={longitude}&limit=8"
        ))?;
        let here = rows.as_array().ok_or_else(none)?.iter().filter_map(parse_server).filter(|s| city["name"] == s.city.as_str());
        let group: Vec<Server> = here.take(2).collect();
        if group.is_empty() {
            return Err(none());
        }
        servers.extend(group);
        found.push(identifier);
    }
    found.sort_unstable();
    if found != ["jp_osaka", "jp_tokyo"] {
        return Err(none());
    }
    Ok(servers)
}

fn check(cancel: Cancel) -> Result<()> {
    if cancel() { Err(Error::Cancelled) } else { Ok(()) }
}

/// Sleep, or stop early when cancelled.
fn pause(duration: Duration, cancel: Cancel) -> Result<()> {
    let deadline = Instant::now() + duration;
    loop {
        check(cancel)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}

fn round1(value: f64) -> f64 {
    f64::from(gfn_core::detection::round_half_even(value * 10.0)) / 10.0
}

/// The middle of some latencies to one decimal, or None without any.
pub fn median(times: &[f64]) -> Option<f64> {
    let mut times = times.to_vec();
    times.sort_by(f64::total_cmp);
    let middle = times.len() / 2;
    match times.len() {
        0 => None,
        n if n % 2 == 1 => Some(round1(times[middle])),
        _ => Some(round1((times[middle - 1] + times[middle]) / 2.0)),
    }
}

fn metrics(samples: usize, times: &[f64]) -> Value {
    let count = times.len().max(1) as f64;
    let mean = times.iter().sum::<f64>() / count;
    let variance = times.iter().map(|t| (t - mean).powi(2)).sum::<f64>() / count;
    json!({"samples": samples, "failures": samples - times.len(), "latency": median(times),
           "variation": (!times.is_empty()).then(|| round1(variance.sqrt()))})
}

/// TCP handshake times through `interface`. `bound` forces the interface, for the direct
/// connection; otherwise the route must already lead there.
fn probe(target: Ipv4Addr, interface: u32, bound: bool, cancel: Cancel) -> Result<Value> {
    let on_route = || -> Result<bool> { Ok(bound || interface_for(target)? == interface) };
    let mut times = Vec::new();
    for _ in 0..SAMPLES {
        check(cancel)?;
        if !on_route()? {
            bail!("The test route did not use the VPN tunnel.");
        }
        times.extend(net::handshake(target, bound.then_some(interface), Duration::from_millis(1500)));
        if !on_route()? {
            bail!("The VPN test route changed during measurement.");
        }
        pause(Duration::from_millis(150), cancel)?;
    }
    Ok(metrics(SAMPLES, &times))
}

/// Loss first, then latency with its variation, then latency. Unreachable servers come last.
fn by_rank(a: &Value, b: &Value) -> Ordering {
    let rank = |row: &Value| {
        let number = |key: &str| row[key].as_f64();
        match (number("failures"), number("samples"), number("latency"), number("variation")) {
            (Some(failures), Some(samples), Some(latency), Some(variation)) => [failures / samples, latency + variation, latency],
            _ => [1.0, f64::INFINITY, f64::INFINITY],
        }
    };
    let (a, b) = (rank(a), rank(b));
    (0..3).map(|i| a[i].total_cmp(&b[i])).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

fn merge(row: &mut Value, more: Value) {
    if let (Some(row), Value::Object(more)) = (row.as_object_mut(), more) {
        row.extend(more);
    }
}

/// Compare the active profile's server with recommended ones and save the best.
pub fn optimize(store: &Store, progress: Progress, cancel: Cancel) -> Result<Value> {
    check(cancel)?;
    progress(json!(["fetch", 0, 0, "", []]));
    let servers = recommendations(&|path| net::https_json(API, &format!("/v1/servers/{path}")))?;
    check(cancel)?;
    let target = net::probe_target()?;
    let mut backend = ProbeTunnel::new(store, target);
    let mut measure = |interface, bound| probe(target, interface, bound, cancel);
    compare(servers, target, &mut backend, &mut measure, progress, cancel)
}

fn compare(
    servers: Vec<Server>,
    target: Ipv4Addr,
    backend: &mut dyn Backend,
    measure: &mut dyn FnMut(u32, bool) -> Result<Value>,
    progress: Progress,
    cancel: Cancel,
) -> Result<Value> {
    let original = backend.current()?;
    let mut candidates = vec![original.clone()];
    for server in servers {
        if !candidates.iter().any(|c| c.address == server.address) {
            candidates.push(server);
        }
    }
    let total = candidates.len() + 1;
    progress(json!(["test", 1, total, "Without VPN", []]));
    check(cancel)?;
    let mut direct = json!({"kind": "direct", "hostname": "Without VPN", "address": "", "public_key": "", "city": "Direct", "load": 0});
    let measured = backend.direct_route().and_then(|route| {
        let interface = route["interface"].as_u64().and_then(|i| u32::try_from(i).ok());
        merge(&mut direct, route);
        measure(interface.ok_or_else(|| Error::msg(NO_DIRECT))?, true)
    });
    match measured {
        Ok(measured) => merge(&mut direct, measured),
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(_) => {
            merge(&mut direct, metrics(SAMPLES, &[]));
            direct["error"] = json!(NO_DIRECT);
        }
    }
    let mut rows = vec![direct.clone()];
    let tested = (|| -> Result<()> {
        backend.prepare()?;
        for (index, server) in candidates.iter().enumerate() {
            check(cancel)?;
            progress(json!(["test", index + 2, total, server.hostname, rows]));
            check(cancel)?;
            backend.activate(server)?;
            let mut row = server.row();
            merge(&mut row, measure(backend.interface(), false)?);
            rows.push(row);
        }
        Ok(())
    })();
    // The probe tunnel goes away however the test ended.
    backend.cleanup()?;
    tested?;
    check(cancel)?;
    let usable = |row: &&Value| {
        row["kind"] == "vpn" && !row["latency"].is_null() && row["failures"].as_u64().is_some_and(|f| f <= SAMPLES as u64 / 4)
    };
    let Some(winner) = rows.iter().filter(usable).min_by(|a, b| by_rank(a, b)).cloned() else {
        bail!("No VPN server passed the connection test. Previous server kept.");
    };
    let best = candidates.iter().find(|s| winner["address"] == s.address.to_string()).unwrap_or(&original);
    rows.sort_by(by_rank);
    let mut report = json!({
        "version": 2, "backend": "split",
        "tested_at": SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()),
        "target": format!("{target}:443"), "target_host": CONTROL_HOSTS[0], "method": "tcp-connect",
        "direct": direct, "best": winner, "results": rows,
    });
    report["direct_fastest"] = json!(direct_connection_is_fastest(&report));
    let current = backend.current()?;
    if (current.address, &current.public_key) != (original.address, &original.public_key) {
        bail!("VPN settings changed during the test. No server was saved.");
    }
    check(cancel)?;
    if let Err(error) = backend.save(best).and_then(|()| check(cancel)) {
        backend.restore()?;
        return Err(error);
    }
    progress(json!(["done", total, total, best.hostname, report["results"]]));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const KEY: &str = "eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=";
    const TARGET: Ipv4Addr = Ipv4Addr::new(66, 22, 131, 132);

    fn server(number: u8, city: &str) -> Server {
        Server {
            hostname: format!("jp{number}.nordvpn.com"),
            address: Ipv4Addr::new(93, 118, 43, number),
            public_key: KEY.into(),
            city: city.into(),
            load: 10,
        }
    }

    fn measured(latency: f64, variation: f64, failures: usize) -> Value {
        json!({"samples": 8, "failures": failures, "latency": latency, "variation": variation})
    }

    fn unreachable() -> Value {
        json!({"samples": 8, "failures": 8, "latency": null, "variation": null})
    }

    fn slow() -> Value {
        measured(100.0, 2.0, 0)
    }

    #[derive(Default)]
    struct Fake {
        events: Vec<String>,
        no_direct: bool,
        fail: &'static str,
        reads: u32,
        changes: bool,
    }

    impl Fake {
        fn act(&mut self, name: &str, event: String) -> Result<()> {
            self.events.push(event);
            if self.fail == name { Err(Error::msg("failed")) } else { Ok(()) }
        }
    }

    impl Backend for Fake {
        fn interface(&self) -> u32 {
            7
        }
        fn current(&mut self) -> Result<Server> {
            self.reads += 1;
            Ok(server(if self.changes && self.reads > 1 { 99 } else { 1 }, "Current"))
        }
        fn direct_route(&mut self) -> Result<Value> {
            if self.no_direct {
                return Err(Error::msg("unavailable"));
            }
            Ok(json!({"interface": 3, "adapter": "a", "gateway": "g", "address": "l"}))
        }
        fn prepare(&mut self) -> Result<()> {
            self.act("prepare", "prepare".into())
        }
        fn activate(&mut self, server: &Server) -> Result<()> {
            self.act("activate", format!("activate {}", server.hostname))
        }
        fn cleanup(&mut self) -> Result<()> {
            self.act("cleanup", "cleanup".into())
        }
        fn save(&mut self, server: &Server) -> Result<()> {
            self.act("save", format!("save {}", server.hostname))
        }
        fn restore(&mut self) -> Result<()> {
            self.act("restore", "restore".into())
        }
    }

    fn search(backend: &mut Fake, direct: Value, vpn: [Value; 3]) -> Result<Value> {
        let mut vpn = vpn.into_iter();
        let mut measure = |interface, bound| {
            assert_eq!(interface, if bound { 3 } else { 7 });
            Ok(if bound { direct.clone() } else { vpn.next().unwrap() })
        };
        // The current server appears again in the recommendations and is tested once.
        let servers = vec![server(2, "Tokyo"), server(3, "Osaka"), server(1, "Tokyo")];
        compare(servers, TARGET, backend, &mut measure, &mut |_| {}, &|| false)
    }

    #[test]
    fn the_best_server_is_saved_after_cleanup() {
        let mut backend = Fake::default();
        let mut report = search(&mut backend, slow(), [measured(50.0, 2.0, 0), measured(20.0, 2.0, 1), measured(25.0, 2.0, 0)]).unwrap();
        assert_eq!(report["best"]["hostname"], "jp3.nordvpn.com");
        assert_eq!(backend.events[backend.events.len() - 2..], ["cleanup", "save jp3.nordvpn.com"]);
        assert_eq!(report["target"], "66.22.131.132:443");
        assert_eq!(report["target_host"], CONTROL_HOSTS[0]);
        assert_eq!(report["results"].as_array().unwrap().len(), 4);
        assert_eq!(report["direct"]["gateway"], "g");
        assert_eq!(report["direct_fastest"], false);
        // The app accepts what was written. A fixed time, because the last digit of one may change in a file.
        assert!(report["tested_at"].as_f64().unwrap() > 1.7e9);
        report["tested_at"] = json!(1.0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.json");
        std::fs::write(&path, report.to_string()).unwrap();
        assert_eq!(crate::report::load_report(&path), report);
    }

    #[test]
    fn variation_counts_and_the_current_server_can_win() {
        let report = search(&mut Fake::default(), slow(), [measured(30.0, 1.0, 0), measured(25.0, 20.0, 0), measured(40.0, 2.0, 0)]);
        assert_eq!(report.unwrap()["best"]["hostname"], "jp1.nordvpn.com");
    }

    #[test]
    fn going_direct_is_fastest_only_with_a_clean_win() {
        let vpn = || [measured(50.0, 2.0, 0), measured(20.0, 2.0, 0), measured(40.0, 2.0, 0)];
        let mut backend = Fake::default();
        let report = search(&mut backend, measured(10.0, 1.0, 0), vpn()).unwrap();
        assert_eq!(report["direct_fastest"], true);
        assert_eq!(report["results"][0]["kind"], "direct");
        assert_eq!(backend.events.last().unwrap(), "save jp2.nordvpn.com");
        for direct in [measured(80.0, 2.0, 0), unreachable(), measured(20.0, 2.0, 0), measured(10.0, 1.0, 1)] {
            assert_eq!(search(&mut Fake::default(), direct, vpn()).unwrap()["direct_fastest"], false);
        }
        let report = search(&mut Fake { no_direct: true, ..Fake::default() }, slow(), vpn()).unwrap();
        assert!(report["direct"]["latency"].is_null());
        assert_eq!(report["direct"]["error"], NO_DIRECT);
    }

    #[test]
    fn failures_never_save() {
        let vpn = || [measured(50.0, 2.0, 0), measured(20.0, 2.0, 0), measured(40.0, 2.0, 0)];
        let mut backend = Fake::default();
        let error = search(&mut backend, slow(), [unreachable(), unreachable(), unreachable()]).unwrap_err();
        assert!(error.to_string().starts_with("No VPN server passed"));
        assert_eq!(backend.events.last().unwrap(), "cleanup");
        for fail in ["prepare", "activate", "cleanup"] {
            let mut backend = Fake { fail, ..Fake::default() };
            assert_eq!(search(&mut backend, slow(), vpn()).unwrap_err().to_string(), "failed");
            assert_eq!(backend.events.last().unwrap(), "cleanup", "{fail}");
        }
        let mut backend = Fake { fail: "save", ..Fake::default() };
        assert!(search(&mut backend, slow(), vpn()).is_err());
        assert_eq!(backend.events.last().unwrap(), "restore");
        let mut backend = Fake { changes: true, ..Fake::default() };
        assert!(search(&mut backend, slow(), vpn()).unwrap_err().to_string().starts_with("VPN settings changed"));
        assert_eq!(backend.events.last().unwrap(), "cleanup");
    }

    /// Cancel at every point where the comparison looks, and check what it leaves.
    #[test]
    fn cancelling_anywhere_leaves_the_previous_server() {
        let mut finished = false;
        for limit in 1..40 {
            let (checks, mut backend) = (Cell::new(0), Fake::default());
            let cancel = || {
                checks.set(checks.get() + 1);
                checks.get() >= limit
            };
            let mut measure = |_, _| check(&cancel).map(|()| measured(40.0, 2.0, 0));
            let result = compare(vec![server(2, "Tokyo")], TARGET, &mut backend, &mut measure, &mut |_| {}, &cancel);
            let has = |name: &str| backend.events.iter().any(|e| e.starts_with(name));
            match result {
                Ok(_) => {
                    assert!(has("save") && !has("restore"));
                    finished = true;
                }
                Err(error) => {
                    assert_eq!(error, Error::Cancelled);
                    assert_eq!(has("save"), has("restore"));
                    assert_eq!(has("prepare"), has("cleanup"));
                }
            }
        }
        assert!(finished);
    }

    fn row(number: u8, city: &str) -> Value {
        json!({"hostname": format!("jp{number}.nordvpn.com"), "station": format!("93.118.43.{number}"), "status": "online", "load": 10,
               "locations": [{"country": {"code": "JP", "city": {"name": city}}}],
               "technologies": [{"identifier": "wireguard_udp", "metadata": [{"name": "public_key", "value": KEY}], "pivot": {"status": "online"}}]})
    }

    #[test]
    fn only_complete_japanese_wireguard_servers_are_accepted() {
        assert_eq!(parse_server(&row(2, "Tokyo")), Some(server(2, "Tokyo")));
        for (key, value) in [
            ("station", json!("127.0.0.1")),
            ("station", json!("invalid")),
            ("status", json!("offline")),
            ("hostname", json!("malicious.example")),
            ("hostname", json!("jp.nordvpn.com")),
            ("hostname", json!("jp1x.nordvpn.com")),
            ("technologies", json!([])),
            ("locations", json!([])),
            ("load", json!(null)),
        ] {
            let mut bad = row(2, "Tokyo");
            bad[key] = value;
            assert_eq!(parse_server(&bad), None, "{key}");
        }
    }

    #[test]
    fn recommendations_cover_both_cities() {
        let fetch = |osaka: bool| {
            move |path: &str| -> Result<Value> {
                if path == "countries" {
                    let cities = json!([{"identifier": "jp_tokyo", "name": "Tokyo", "latitude": 35.5, "longitude": 139},
                                        {"identifier": "jp_osaka", "name": "Osaka", "latitude": 34, "longitude": 135},
                                        {"identifier": "jp_other", "name": "Other", "latitude": 1, "longitude": 1}]);
                    return Ok(json!([{"code": "KR"}, {"code": "JP", "id": 108, "cities": cities}]));
                }
                assert!(path.contains("filters%5Bcountry_id%5D=108&") && !path.contains("latitude%5D=1&"));
                let mut rows = vec![row(2, "Tokyo")];
                if osaka && path.contains("latitude%5D=34&") {
                    rows.extend([row(3, "Osaka"), row(4, "Osaka"), row(5, "Osaka")]);
                }
                Ok(json!(rows))
            }
        };
        let names: Vec<String> = recommendations(&fetch(true)).unwrap().into_iter().map(|s| s.hostname).collect();
        assert_eq!(names, ["jp2.nordvpn.com", "jp3.nordvpn.com", "jp4.nordvpn.com"]);
        assert_eq!(recommendations(&fetch(false)).unwrap_err().to_string(), NO_SERVERS);
    }

    #[test]
    fn metrics_match_the_saved_format() {
        assert_eq!(metrics(8, &[10.0, 20.0, 30.0, 40.0]), json!({"samples": 8, "failures": 4, "latency": 25.0, "variation": 11.2}));
        assert_eq!(metrics(8, &[]), unreachable());
    }

    #[test]
    #[ignore = "asks NordVPN's public server list"]
    fn live_recommendations() {
        let servers = recommendations(&|path| net::https_json(API, &format!("/v1/servers/{path}"))).unwrap();
        for server in &servers {
            println!("{} {} {}", server.hostname, server.city, server.load);
        }
        assert!(servers.len() >= 2);
    }
}
