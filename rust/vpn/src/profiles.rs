//! VPN profiles: the providers and countries, where each profile is kept, and a strict WireGuard
//! import. Files are written in the same format since the first version of the service.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};

use gfn_core::{Error, Result, bail};
use serde_json::Value;

use crate::{FAILED, plain};

/// The largest request body the service reads.
pub const FRAME_LIMIT: usize = 32768;
/// The largest WireGuard file accepted for import.
pub const FILE_LIMIT: usize = 8192;
/// NordVPN Japan, the only profile with a server comparison.
pub const LEGACY: (&str, &str) = ("nord", "JP");
pub const PROVIDERS: [(&str, &str, &str); 4] = [
    ("nord", "NordVPN", "https://support.nordvpn.com/hc/en-us/articles/51470867535633"),
    ("proton", "Proton VPN (Free / Plus)", "https://protonvpn.com/support/wireguard-configurations"),
    ("mullvad", "Mullvad", "https://mullvad.net/en/help/wireguard-app-windows"),
    ("surfshark", "Surfshark", "https://support.surfshark.com/hc/en-us/articles/6586553044498"),
];
pub const COUNTRIES: [(&str, &str); 43] = [
    ("JP", "Japan"), ("KR", "South Korea"), ("SG", "Singapore"), ("HK", "Hong Kong"),
    ("TW", "Taiwan"), ("US", "United States"), ("CA", "Canada"), ("GB", "United Kingdom"),
    ("AU", "Australia"), ("AT", "Austria"), ("BE", "Belgium"), ("BR", "Brazil"),
    ("CH", "Switzerland"), ("CL", "Chile"), ("CO", "Colombia"), ("CZ", "Czechia"),
    ("DE", "Germany"), ("DK", "Denmark"), ("ES", "Spain"), ("FI", "Finland"),
    ("FR", "France"), ("GR", "Greece"), ("HU", "Hungary"), ("ID", "Indonesia"),
    ("IE", "Ireland"), ("IL", "Israel"), ("IN", "India"), ("IT", "Italy"),
    ("MX", "Mexico"), ("MY", "Malaysia"), ("NL", "Netherlands"), ("NO", "Norway"),
    ("NZ", "New Zealand"), ("PH", "Philippines"), ("PL", "Poland"), ("PT", "Portugal"),
    ("RO", "Romania"), ("SE", "Sweden"), ("TH", "Thailand"), ("TR", "Türkiye"),
    ("UA", "Ukraine"), ("VN", "Vietnam"), ("ZA", "South Africa"),
];
const INVALID: &str = "Choose a valid single-server WireGuard .conf file with an IPv4 address.";
const UNRESOLVED: &str = "Could not resolve the WireGuard server to a public IPv4 address.";

pub fn country_name(code: &str) -> &'static str {
    COUNTRIES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or("")
}

pub fn provider(code: &str) -> Option<(&'static str, &'static str)> {
    PROVIDERS.iter().find(|(c, _, _)| *c == code).map(|(_, n, u)| (*n, *u))
}

/// Routable on the public internet, so never a LAN, loopback or reserved address.
pub fn is_global(address: Ipv4Addr) -> bool {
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

/// The service's profile folder.
#[derive(Clone)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    /// Only names from the lists above reach the file system.
    pub fn path(&self, provider: &str, country: &str) -> Result<PathBuf> {
        let provider = PROVIDERS.iter().find(|(code, _, _)| *code == provider);
        let country = COUNTRIES.iter().find(|(code, _)| *code == country);
        let (Some((provider, _, _)), Some((country, _))) = (provider, country) else {
            bail!("Choose a VPN provider and country.");
        };
        Ok(if (*provider, *country) == LEGACY {
            self.dir.join("gfn-jp.conf")
        } else {
            self.dir.join("profiles").join(format!("{provider}-{country}.conf"))
        })
    }

    pub fn active(&self) -> (String, String) {
        let saved = || -> Option<(String, String)> {
            let text = std::fs::read_to_string(self.dir.join("selected.json")).ok()?;
            let value: Value = serde_json::from_str(&text).ok()?;
            let [provider, country] = value.as_array()?.as_slice() else { return None };
            let (provider, country) = (provider.as_str()?, country.as_str()?);
            self.path(provider, country).ok()?.is_file().then(|| (provider.into(), country.into()))
        };
        saved().unwrap_or_else(|| (LEGACY.0.into(), LEGACY.1.into()))
    }

    pub fn active_path(&self) -> PathBuf {
        let (provider, country) = self.active();
        self.path(&provider, &country).unwrap_or_else(|_| self.dir.join("gfn-jp.conf"))
    }

    pub fn read_active(&self) -> Result<Config> {
        let missing = || Error::msg("Import a WireGuard profile in VPN settings first.");
        let file = std::fs::File::open(self.active_path()).map_err(|_| missing())?;
        let mut bytes = Vec::new();
        file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|_| missing())?;
        Config::parse(&String::from_utf8(bytes).map_err(|_| Error::msg(INVALID))?)
    }
}

/// Write a whole file or leave the old one.
pub fn atomic_text(path: &Path, content: &str) -> Result<()> {
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("tmp");
        let result = std::fs::File::create(&temporary)
            .and_then(|mut file| file.write_all(content.as_bytes()).and_then(|()| file.sync_all()))
            .and_then(|()| std::fs::rename(&temporary, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    };
    write().map_err(|_| Error::msg(FAILED))
}

/// One interface and one peer. Rebuilt from an allowlist on import, so WireGuard never sees the
/// source text: its PostUp lines would run as the system account.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    private_key: String,
    address: Ipv4Addr,
    mtu: Option<u32>,
    pub public_key: String,
    pub endpoint: String,
    pub preshared_key: Option<String>,
    keepalive: Option<u32>,
    pub allowed_ips: Vec<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Config> {
        parse(text).ok_or_else(|| Error::msg(INVALID))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        atomic_text(path, &self.text())
    }

    fn text(&self) -> String {
        let mut text = format!("[Interface]\nPrivateKey = {}\nAddress = {}/32\n", self.private_key, self.address);
        if let Some(mtu) = self.mtu {
            text += &format!("MTU = {mtu}\n");
        }
        text += &format!("\n[Peer]\nPublicKey = {}\nEndpoint = {}\n", self.public_key, self.endpoint);
        if let Some(key) = &self.preshared_key {
            text += &format!("PresharedKey = {key}\n");
        }
        if let Some(seconds) = self.keepalive {
            text += &format!("PersistentKeepalive = {seconds}\n");
        }
        if !self.allowed_ips.is_empty() {
            text += &format!("AllowedIPs = {}\n", self.allowed_ips.join(", "));
        }
        text + "\n"
    }

    pub fn host(&self) -> &str {
        self.endpoint.rsplit_once(':').map_or("", |(host, _)| host)
    }

    /// The server's address now, and its port.
    pub fn server(&self) -> Result<(Ipv4Addr, u16)> {
        let (host, port) = self.endpoint.rsplit_once(':').ok_or_else(|| Error::msg(INVALID))?;
        let port: u16 = port.parse().map_err(|_| Error::msg(INVALID))?;
        if let Ok(address) = host.parse() {
            return public_server(&[address]).map(|address| (address, port));
        }
        // The final dot keeps the PC's DNS suffixes out of the lookup.
        let found: Vec<Ipv4Addr> = (format!("{host}."), port)
            .to_socket_addrs()
            .map_err(|_| Error::msg(UNRESOLVED))?
            .filter_map(|a| if let SocketAddr::V4(v4) = a { Some(*v4.ip()) } else { None })
            .collect();
        public_server(&found).map(|address| (address, port))
    }
}

/// The first address, if every address is public.
fn public_server(addresses: &[Ipv4Addr]) -> Result<Ipv4Addr> {
    match addresses.first() {
        Some(first) if addresses.iter().all(|a| is_global(*a)) => Ok(*first),
        _ => bail!("{UNRESOLVED}"),
    }
}

/// A full DNS name: two or more labels, the last one starting with a letter.
fn dns_name(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| label(l))
        && labels.last().is_some_and(|l| l.len() >= 2 && l.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// Standard base64 of exactly 32 bytes, as every WireGuard key is.
pub fn is_key(text: &str) -> bool {
    let digit = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    text.len() == 44 && text.ends_with('=') && text.bytes().take(43).all(|b| digit(b).is_some())
}

fn whole_number(text: &str, low: u32, high: u32) -> Option<u32> {
    if text.is_empty() || text.len() > 5 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| (low..=high).contains(n))
}

/// A line without its comment: `#` or `;` at the start or after a space.
fn uncommented(line: &str) -> &str {
    let mut previous = ' ';
    for (index, ch) in line.char_indices() {
        if matches!(ch, '#' | ';') && previous.is_whitespace() {
            return &line[..index];
        }
        previous = ch;
    }
    line
}

fn parse(text: &str) -> Option<Config> {
    const INTERFACE: [&str; 5] = ["Address", "PrivateKey", "ListenPort", "MTU", "DNS"];
    const PEER: [&str; 5] = ["PublicKey", "PresharedKey", "Endpoint", "AllowedIPs", "PersistentKeepalive"];
    if text.len() > FILE_LIMIT {
        return None;
    }
    let mut sections: [Option<Vec<(&str, &str)>>; 2] = [None, None];
    let mut current = None;
    // The indent of the value being read. A deeper line would continue it, which no setting allows.
    let mut indent = usize::MAX;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = uncommented(line);
        let content = line.trim();
        if content.is_empty() {
            indent = usize::MAX;
            continue;
        }
        let depth = line.len() - line.trim_start().len();
        if depth > indent {
            return None;
        }
        if content.starts_with('[') {
            let index = match content {
                "[Interface]" => 0,
                "[Peer]" => 1,
                _ => return None,
            };
            if sections[index].is_some() {
                return None;
            }
            sections[index] = Some(Vec::new());
            current = Some(index);
            indent = usize::MAX;
            continue;
        }
        let (key, value) = content.split_once('=')?;
        let (key, value) = (key.trim(), value.trim());
        let index = current?;
        let known = if index == 0 { INTERFACE } else { PEER };
        let section = sections[index].as_mut()?;
        if !known.contains(&key) || section.iter().any(|(k, _)| *k == key) {
            return None;
        }
        if !value.bytes().all(|b| (32..127).contains(&b)) {
            return None;
        }
        section.push((key, value));
        indent = depth;
    }
    let [Some(interface), Some(peer)] = sections else { return None };
    let get = |section: &[(&str, &str)], key: &str| section.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string());

    let mut ipv4 = Vec::new();
    for value in get(&interface, "Address")?.split(',') {
        let value = value.trim();
        let (address, prefix) = value.split_once('/').map_or((value, None), |(a, p)| (a, Some(p)));
        let limit = if let Ok(address) = address.parse::<Ipv4Addr>() {
            ipv4.push(address);
            32
        } else {
            address.parse::<Ipv6Addr>().ok()?;
            128
        };
        if let Some(prefix) = prefix {
            whole_number(prefix, 0, limit)?;
        }
    }
    let [address] = ipv4[..] else { return None };
    let [a, b, _, _] = address.octets();
    if !(address.is_private() || (a == 100 && (64..128).contains(&b))) {
        return None;
    }
    let (private_key, public_key) = (get(&interface, "PrivateKey")?, get(&peer, "PublicKey")?);
    let preshared_key = get(&peer, "PresharedKey");
    if !is_key(&private_key) || !is_key(&public_key) || preshared_key.as_ref().is_some_and(|k| !is_key(k)) {
        return None;
    }
    let endpoint = get(&peer, "Endpoint")?;
    let (host, port) = endpoint.rsplit_once(':')?;
    let port = whole_number(port, 1, 65535)?;
    if !dns_name(host) && !host.parse::<Ipv4Addr>().is_ok_and(is_global) {
        return None;
    }
    let number = |text: Option<String>, low, high| match text {
        Some(text) => whole_number(&text, low, high).map(Some),
        None => Some(None),
    };
    Some(Config {
        private_key,
        address,
        mtu: number(get(&interface, "MTU"), 576, 9000)?,
        public_key,
        endpoint: format!("{}:{port}", host.to_ascii_lowercase()),
        preshared_key,
        keepalive: number(get(&peer, "PersistentKeepalive"), 0, 65535)?,
        // The file's own routes are dropped: only GFN's go through the tunnel.
        allowed_ips: Vec::new(),
    })
}

/// Remove a file that may already be gone.
pub fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => plain(Err(error)),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // Bytes 0..32 and 32..64, not real keys.
    pub const PRIVATE: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    pub const PUBLIC: &str = "ICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj8=";

    pub fn profile(address: &str, endpoint: &str, extra: &str) -> String {
        format!(
            "# Downloaded profile\n[Interface]\nPrivateKey = {PRIVATE}\nAddress = {address}\nDNS = 10.2.0.1\n{extra}\n\
             [Peer]\nPublicKey = {PUBLIC}\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = {endpoint}\nPersistentKeepalive = 25\n"
        )
    }

    pub fn sample() -> String {
        profile("10.2.0.2/32, fd00::2/128", "vpn.example.com:51820", "")
    }

    #[test]
    fn accepts_single_peer_downloads() {
        for (source, address, endpoint) in [
            (sample(), "10.2.0.2", "vpn.example.com:51820"),
            (profile("10.65.1.2/32, fc00:bbbb:bbbb:bb01::2/128", "8.8.4.4:51820", ""), "10.65.1.2", "8.8.4.4:51820"),
            (profile("10.14.0.2/16", "JP-tok.prod.surfshark.com:51820", ""), "10.14.0.2", "jp-tok.prod.surfshark.com:51820"),
            (profile("10.5.0.2", "jp123.nordvpn.com:51820", "MTU = 1400 # comment"), "10.5.0.2", "jp123.nordvpn.com:51820"),
            (sample().replace('\n', "\r\n"), "10.2.0.2", "vpn.example.com:51820"),
            (format!("\u{feff}{}", sample()), "10.2.0.2", "vpn.example.com:51820"),
        ] {
            let Ok(config) = Config::parse(&source) else { panic!("{address}") };
            assert_eq!((config.address.to_string().as_str(), config.endpoint.as_str()), (address, endpoint));
            assert_eq!((config.keepalive, config.allowed_ips.len()), (Some(25), 0));
            assert!(!config.text().contains("DNS") && !config.text().contains("0.0.0.0/0"));
            // A saved profile reads back the same.
            assert!(Config::parse(&config.text()).is_ok_and(|again| again == config));
        }
    }

    #[test]
    fn rejects_what_wireguard_must_not_get() {
        let extra = |line: &str| profile("10.2.0.2/32", "vpn.example.com:51820", line);
        for source in [
            extra("PostUp = arbitrary text"),
            extra("Table = off"),
            extra("MTU = 1400\n  extra"),
            extra("MTU = 1400\n  PostUp = calc"),
            extra("MTU = 100"),
            extra("[Other]"),
            extra("privatekey = x"),
            extra(&format!("PrivateKey = {PRIVATE}")),
            sample() + "\n[Peer]\nPublicKey = duplicate",
            profile("192.0.2.42/32", "vpn.example.com:51820", ""),
            profile("::1/128", "vpn.example.com:51820", ""),
            profile("10.2.0.2/32, 10.2.0.3/32", "vpn.example.com:51820", ""),
            profile("10.2.0.2/33", "vpn.example.com:51820", ""),
            profile("10.2.0.2/32", "127.0.0.1:51820", ""),
            profile("10.2.0.2/32", "224.0.0.1:51820", ""),
            profile("10.2.0.2/32", "vpn.example.com:65536", ""),
            profile("10.2.0.2/32", "vpn.example.com:0", ""),
            profile("10.2.0.2/32", "localhost:51820", ""),
            profile("10.2.0.2/32", "vpn.example.com&calc:51820", ""),
            sample().replace(PRIVATE, "malformed"),
            sample().replace(PUBLIC, ""),
            sample() + &"#".repeat(8192),
            String::new(),
        ] {
            let error = Config::parse(&source).err().map(|e| e.to_string());
            assert_eq!(error.as_deref(), Some(INVALID), "{source}");
        }
    }

    #[test]
    fn a_server_must_resolve_to_public_addresses_only() {
        let (public, private) = (Ipv4Addr::new(8, 8, 4, 4), Ipv4Addr::new(192, 168, 1, 1));
        assert_eq!(public_server(&[public]).unwrap(), public);
        for addresses in [&[][..], &[private], &[public, private]] {
            assert_eq!(public_server(addresses).unwrap_err().to_string(), UNRESOLVED);
        }
    }

    #[test]
    fn paths_use_only_listed_names() {
        let store = Store { dir: PathBuf::from("vpn") };
        assert_eq!(store.path("nord", "JP").unwrap(), Path::new("vpn").join("gfn-jp.conf"));
        assert_eq!(store.path("proton", "JP").unwrap(), Path::new("vpn").join("profiles").join("proton-JP.conf"));
        for (provider, country) in [("proton", "../JP"), ("../proton", "JP"), ("express", "JP"), ("", "JP")] {
            assert!(store.path(provider, country).is_err());
        }
    }
}
