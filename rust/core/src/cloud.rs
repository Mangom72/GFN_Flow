//! Cloud save in the hidden app folder of the user's Google Drive: what is saved, the optional
//! sync passphrase, the Google sign-in helpers and the sync decision. The network and Windows
//! parts live in the app.

use std::collections::BTreeMap;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::library::{Secrets, atomic_write};
use crate::{Error, Result, bail};

pub const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
pub const DRIVE: &str = "https://www.googleapis.com";
/// Only the app's own hidden folder in Drive, and the account's email address.
pub const SCOPES: &str = "https://www.googleapis.com/auth/drive.appdata openid email";
pub const FILE_NAME: &str = "gfn-flow-sync.json";
const FORMAT: &str = "gfn-flow-sync";
const AAD: &[u8] = b"gfn-flow-sync 1";

/// Files of the config folder that are saved. history.json stays on each PC.
const FILES: [&str; 4] = ["library.json", "workflows.json", "settings.json", "profiles.ini"];
const IMAGES: &str = "visual-images";
const IMAGE_LIMIT: u64 = 40_000_000;
/// A sync passphrase needs at least this many characters.
pub const PASSPHRASE_MIN: usize = 8;

/// Settings that belong to this PC (the Google app, passphrase choice and similar).
fn local_setting(key: &str) -> bool {
    key.starts_with("cloud_")
}

/// Everything that is saved: config files as text, visual workflow images and saved passwords.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// File name in visual-images → base64 PNG.
    #[serde(default)]
    pub images: BTreeMap<String, String>,
    /// Credential key → secret (game accounts and passwords).
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
}

fn credential_keys(value: &Value, keys: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match (key.as_str(), value) {
                    ("credential_key" | "account_key", Value::String(text)) if !text.is_empty() => keys.push(text.clone()),
                    _ => credential_keys(value, keys),
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|v| credential_keys(v, keys)),
        _ => {}
    }
}

impl Snapshot {
    /// Read the config folder; with `secrets`, also the passwords its macros use.
    pub fn collect(config: &Path, secrets: Option<&dyn Secrets>) -> Result<Snapshot> {
        let mut snapshot = Snapshot::default();
        for name in FILES {
            let Ok(bytes) = std::fs::read(config.join(name)) else { continue };
            let Ok(text) = String::from_utf8(bytes) else { continue };
            let text = text.trim_start_matches('\u{feff}').to_string();
            let text = if name == "settings.json" { shared_settings(&text)? } else { text };
            snapshot.files.insert(name.into(), text);
        }
        if let Ok(entries) = std::fs::read_dir(config.join(IMAGES)) {
            let mut total = 0;
            let mut names: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "png")).collect();
            names.sort();
            for path in names {
                let (Some(name), Ok(bytes)) = (path.file_name().and_then(|n| n.to_str()), std::fs::read(&path)) else { continue };
                total += bytes.len() as u64;
                if total > IMAGE_LIMIT {
                    bail!("Visual workflow images are too large to save in the cloud.");
                }
                snapshot.images.insert(name.into(), STANDARD.encode(bytes));
            }
        }
        if let (Some(secrets), Some(library)) = (secrets, snapshot.files.get("library.json")) {
            let mut keys = Vec::new();
            credential_keys(&serde_json::from_str(library)?, &mut keys);
            for key in keys {
                if let Ok(value) = secrets.get(&key) {
                    snapshot.secrets.insert(key, value);
                }
            }
        }
        Ok(snapshot)
    }

    /// Identifies the content; equal snapshots have equal hashes.
    pub fn hash(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// No macros and no visual workflows: a new install.
    pub fn is_empty(&self) -> bool {
        let count = |file: &str, list: &str| {
            self.files
                .get(file)
                .and_then(|t| serde_json::from_str::<Value>(t).ok())
                .and_then(|v| v.get(list).and_then(Value::as_array).map(Vec::len))
                .unwrap_or(0)
        };
        count("library.json", "macros") == 0 && count("workflows.json", "workflows") == 0
    }

    /// Write the snapshot over the config folder, after copying the current files to `backup`.
    /// Settings of this PC (cloud_*) are kept; passwords are added to `secrets`.
    pub fn apply(&self, config: &Path, backup: &Path, secrets: Option<&dyn Secrets>) -> Result<()> {
        for name in ["library.json", "workflows.json", "settings.json"] {
            if let Some(text) = self.files.get(name) {
                serde_json::from_str::<Value>(text).map_err(|_| Error::msg("The cloud copy is damaged and was not used."))?;
            }
        }
        for (name, data) in &self.images {
            if !safe_name(name) || STANDARD.decode(data).is_err() {
                bail!("The cloud copy is damaged and was not used.");
            }
        }
        std::fs::create_dir_all(backup)?;
        for name in FILES {
            if config.join(name).exists() {
                std::fs::copy(config.join(name), backup.join(name))?;
            }
        }
        for (name, text) in &self.files {
            if !FILES.contains(&name.as_str()) {
                continue;
            }
            let path = config.join(name);
            if name == "settings.json" {
                let mut remote: Map<String, Value> = serde_json::from_str(text)?;
                remote.retain(|k, _| !local_setting(k));
                if let Ok(Value::Object(current)) = std::fs::read_to_string(&path).map(|t| serde_json::from_str(&t).unwrap_or(Value::Null)) {
                    remote.extend(current.into_iter().filter(|(k, _)| local_setting(k)));
                }
                atomic_write(&path, &Value::Object(remote))?;
            } else {
                let temporary = path.with_extension("cloud.tmp");
                std::fs::write(&temporary, text)?;
                std::fs::rename(&temporary, &path)?;
            }
        }
        if !self.images.is_empty() {
            let folder = config.join(IMAGES);
            std::fs::create_dir_all(&folder)?;
            for (name, data) in &self.images {
                let bytes = STANDARD.decode(data).unwrap_or_default();
                if std::fs::read(folder.join(name)).ok().as_deref() != Some(&bytes[..]) {
                    std::fs::write(folder.join(name), bytes)?;
                }
            }
        }
        if let Some(secrets) = secrets {
            for (key, value) in &self.secrets {
                secrets.store(key, value)?;
            }
        }
        Ok(())
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && name.ends_with(".png") && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && !name.starts_with('.')
}

fn shared_settings(text: &str) -> Result<String> {
    let mut map: Map<String, Value> = serde_json::from_str(text)?;
    map.retain(|k, _| !local_setting(k));
    Ok(serde_json::to_string_pretty(&map)?)
}

// ----- The file in Drive -----

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the system random number generator failed");
    bytes
}

fn key_for(passphrase: &str, salt: &[u8], memory: u32, passes: u32) -> Result<[u8; 32]> {
    let params = argon2::Params::new(memory, passes, 1, Some(32)).map_err(|_| Error::msg("Invalid sync passphrase settings."))?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = [0u8; 32];
    argon.hash_password_into(passphrase.as_bytes(), salt, &mut key).map_err(|_| Error::msg("Invalid sync passphrase."))?;
    Ok(key)
}

/// The file for Drive: the snapshot as is, or locked with the sync passphrase.
pub fn seal(snapshot: &Snapshot, passphrase: Option<&str>) -> Result<Vec<u8>> {
    let Some(passphrase) = passphrase else {
        return Ok(serde_json::to_vec(&json!({"format": FORMAT, "version": 1, "encryption": "none", "data": snapshot}))?);
    };
    let (salt, nonce) = (random_bytes::<16>(), random_bytes::<24>());
    let (memory, passes) = (19_456, 2);
    let key = key_for(passphrase, &salt, memory, passes)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let plain = serde_json::to_vec(snapshot)?;
    let data = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: &plain, aad: AAD })
        .map_err(|_| Error::msg("The cloud copy could not be locked."))?;
    Ok(serde_json::to_vec(&json!({
        "format": FORMAT, "version": 1, "encryption": "passphrase",
        "kdf": {"name": "argon2id", "memory": memory, "passes": passes, "salt": STANDARD.encode(salt)},
        "nonce": STANDARD.encode(nonce), "data": STANDARD.encode(data),
    }))?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsealed {
    Open { snapshot: Snapshot, encrypted: bool },
    /// Locked with a sync passphrase this PC does not have (`wrong`: it has another one).
    Locked { wrong: bool },
}

pub fn unseal(bytes: &[u8], passphrase: Option<&str>) -> Result<Unsealed> {
    let damaged = || Error::msg("The cloud copy is damaged and was not used.");
    let file: Value = serde_json::from_slice(bytes).map_err(|_| damaged())?;
    if file.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(damaged());
    }
    if file.get("version").and_then(Value::as_i64) != Some(1) {
        bail!("The cloud copy was saved by a newer GFN Flow. Update GFN Flow first.");
    }
    match file.get("encryption").and_then(Value::as_str) {
        Some("none") => {
            let snapshot = serde_json::from_value(file.get("data").cloned().unwrap_or_default()).map_err(|_| damaged())?;
            Ok(Unsealed::Open { snapshot, encrypted: false })
        }
        Some("passphrase") => {
            let Some(passphrase) = passphrase else { return Ok(Unsealed::Locked { wrong: false }) };
            let text = |v: Option<&Value>| v.and_then(Value::as_str).and_then(|s| STANDARD.decode(s).ok()).ok_or_else(damaged);
            let kdf = file.get("kdf").ok_or_else(damaged)?;
            let number = |key: &str| kdf.get(key).and_then(Value::as_u64).filter(|n| (1..=1_048_576).contains(n)).ok_or_else(damaged);
            let (salt, nonce, data) = (text(kdf.get("salt"))?, text(file.get("nonce"))?, text(file.get("data"))?);
            if nonce.len() != 24 || kdf.get("name").and_then(Value::as_str) != Some("argon2id") {
                return Err(damaged());
            }
            let key = key_for(passphrase, &salt, number("memory")? as u32, number("passes")? as u32)?;
            let cipher = XChaCha20Poly1305::new((&key).into());
            let Ok(plain) = cipher.decrypt(XNonce::from_slice(&nonce), Payload { msg: &data, aad: AAD }) else {
                return Ok(Unsealed::Locked { wrong: true });
            };
            Ok(Unsealed::Open { snapshot: serde_json::from_slice(&plain).map_err(|_| damaged())?, encrypted: true })
        }
        _ => Err(damaged()),
    }
}

// ----- Sync -----

/// What this PC last agreed with the cloud on. Kept in the state folder, never synced.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudState {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub file_id: String,
    /// The cloud file's revision this PC last uploaded or used.
    #[serde(default)]
    pub rev: String,
    /// The hash of this PC's content at that moment.
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub encrypted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: String,
    pub rev: String,
}

/// The cloud file: Google Drive in the app, a map in tests.
pub trait Remote {
    fn find(&mut self) -> Result<Option<RemoteFile>>;
    fn download(&mut self, id: &str) -> Result<Vec<u8>>;
    /// Create (id None) or replace the file; returns its id.
    fn upload(&mut self, id: Option<&str>, body: &[u8], rev: &str) -> Result<String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Force {
    None,
    Upload,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    UpToDate,
    Uploaded,
    /// Use the cloud copy here: it changed and this PC did not.
    Download(Box<Snapshot>),
    /// Both changed; the user chooses.
    Conflict(Box<Snapshot>),
    Locked { wrong: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub outcome: Outcome,
    /// The state to keep once the outcome is done (after a download is applied).
    pub state: CloudState,
    /// The hash of the local content this step compared.
    pub local_hash: String,
}

/// Compare this PC's content with the cloud copy and upload when only this PC changed.
pub fn sync(
    remote: &mut dyn Remote,
    state: &CloudState,
    local: &Snapshot,
    passphrase: Option<&str>,
    encrypt: bool,
    force: Force,
) -> Result<Step> {
    let hash = local.hash();
    let step = |outcome, state| Ok(Step { outcome, state, local_hash: hash.clone() });
    let locked = || step(Outcome::Locked { wrong: false }, state.clone());
    let upload = |remote: &mut dyn Remote, id: Option<&str>| {
        if encrypt && passphrase.is_none() {
            return locked();
        }
        let rev = URL_SAFE_NO_PAD.encode(random_bytes::<12>());
        let id = remote.upload(id, &seal(local, passphrase.filter(|_| encrypt))?, &rev)?;
        let next = CloudState { file_id: id, rev, hash: hash.clone(), encrypted: encrypt, ..state.clone() };
        step(Outcome::Uploaded, next)
    };
    let Some(file) = remote.find()? else {
        if force == Force::Download {
            bail!("Nothing is saved in the cloud yet.");
        }
        return upload(remote, None);
    };
    if force == Force::Upload {
        return upload(remote, Some(&file.id));
    }
    if file.rev == state.rev && force == Force::None {
        if hash == state.hash && encrypt == state.encrypted {
            return step(Outcome::UpToDate, CloudState { file_id: file.id, ..state.clone() });
        }
        return upload(remote, Some(&file.id));
    }
    let (snapshot, encrypted) = match unseal(&remote.download(&file.id)?, passphrase)? {
        Unsealed::Open { snapshot, encrypted } => (snapshot, encrypted),
        Unsealed::Locked { wrong } => return step(Outcome::Locked { wrong }, state.clone()),
    };
    let next = CloudState { file_id: file.id, rev: file.rev, hash: snapshot.hash(), encrypted, ..state.clone() };
    if force == Force::Download {
        return step(Outcome::Download(Box::new(snapshot)), next);
    }
    if snapshot.hash() == hash {
        return step(Outcome::UpToDate, next);
    }
    let unchanged_here = !state.rev.is_empty() && hash == state.hash;
    if unchanged_here || local.is_empty() {
        return step(Outcome::Download(Box::new(snapshot)), next);
    }
    step(Outcome::Conflict(Box::new(snapshot)), state.clone())
}

// ----- Google sign-in and Drive requests -----

/// Percent-encoding for URLs and forms.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16) {
                Ok(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                Err(_) => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&")
}

/// PKCE: the verifier stays here, its challenge goes to Google.
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Self {
        let verifier = URL_SAFE_NO_PAD.encode(random_bytes::<32>());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Pkce { verifier, challenge }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

pub fn auth_url(client_id: &str, redirect: &str, challenge: &str, state: &str) -> String {
    let query = form(&[
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", SCOPES),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("access_type", "offline"),
        ("prompt", "consent select_account"),
    ]);
    format!("{AUTH_URL}?{query}")
}

/// The code in the browser's request to the local redirect ("GET /?code=…&state=… HTTP/1.1").
/// Ok(None) for other requests, such as the browser asking for an icon.
pub fn redirect_code(request_line: &str, state: &str) -> Result<Option<String>> {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let Some(query) = target.strip_prefix("/?") else { return Ok(None) };
    let values: BTreeMap<String, String> =
        query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect();
    if values.get("state").map(String::as_str) != Some(state) {
        return Ok(None);
    }
    if let Some(error) = values.get("error") {
        if error == "access_denied" {
            bail!("Google sign-in was cancelled.");
        }
        bail!("Google sign-in failed. Try again.");
    }
    values.get("code").filter(|c| !c.is_empty()).cloned().map(Some).ok_or_else(|| Error::msg("Google sign-in failed. Try again."))
}

/// The email address in an OpenID ID token. The token comes straight from Google over HTTPS,
/// so its signature is not checked; it is only shown.
pub fn id_token_email(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?).ok()?;
    claims.get("email").and_then(Value::as_str).map(str::to_string)
}

/// The Drive request that finds the saved file.
pub fn find_url(base: &str) -> String {
    let query = form(&[
        ("spaces", "appDataFolder"),
        ("q", &format!("name = '{FILE_NAME}' and trashed = false")),
        ("fields", "files(id,appProperties)"),
        ("orderBy", "modifiedTime desc"),
    ]);
    format!("{base}/drive/v3/files?{query}")
}

pub fn parse_find(body: &[u8]) -> Result<Option<RemoteFile>> {
    let value: Value = serde_json::from_slice(body)?;
    let Some(file) = value.get("files").and_then(Value::as_array).and_then(|l| l.first()) else { return Ok(None) };
    let id = file.get("id").and_then(Value::as_str).ok_or_else(|| Error::msg("Google Drive sent an unexpected answer."))?;
    let rev = file.pointer("/appProperties/rev").and_then(Value::as_str).unwrap_or("");
    Ok(Some(RemoteFile { id: id.into(), rev: rev.into() }))
}

/// A multipart/related upload body: the metadata, then the file. Returns (content type, body).
pub fn multipart(metadata: &Value, file: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("gfnflow{}", URL_SAFE_NO_PAD.encode(random_bytes::<12>()).replace(['-', '_'], "x"));
    let mut body = format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n--{boundary}\r\nContent-Type: application/json\r\n\r\n").into_bytes();
    body.extend_from_slice(file);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/related; boundary={boundary}"), body)
}

pub fn upload_request(base: &str, id: Option<&str>, rev: &str) -> (&'static str, String, Value) {
    let properties = json!({"rev": rev});
    match id {
        None => (
            "POST",
            format!("{base}/upload/drive/v3/files?uploadType=multipart&fields=id"),
            json!({"name": FILE_NAME, "parents": ["appDataFolder"], "appProperties": properties}),
        ),
        Some(id) => (
            "PATCH",
            format!("{base}/upload/drive/v3/files/{}?uploadType=multipart&fields=id", encode(id)),
            json!({"appProperties": properties}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Store(Mutex<BTreeMap<String, String>>);

    impl Secrets for Store {
        fn get(&self, key: &str) -> Result<String> {
            self.0.lock().unwrap().get(key).cloned().ok_or_else(|| Error::msg("missing"))
        }
        fn store(&self, key: &str, value: &str) -> Result<()> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[derive(Default)]
    struct Fake {
        file: Option<(String, Vec<u8>)>,
        uploads: usize,
    }

    impl Remote for Fake {
        fn find(&mut self) -> Result<Option<RemoteFile>> {
            Ok(self.file.as_ref().map(|(rev, _)| RemoteFile { id: "f1".into(), rev: rev.clone() }))
        }
        fn download(&mut self, _: &str) -> Result<Vec<u8>> {
            Ok(self.file.as_ref().unwrap().1.clone())
        }
        fn upload(&mut self, _: Option<&str>, body: &[u8], rev: &str) -> Result<String> {
            self.uploads += 1;
            self.file = Some((rev.into(), body.to_vec()));
            Ok("f1".into())
        }
    }

    fn config(macros: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let list: Vec<Value> = macros.iter().map(|id| json!({"id": id, "credential_key": format!("auto-macro-{id}-password")})).collect();
        std::fs::write(dir.path().join("library.json"), json!({"version": 2, "macros": list}).to_string()).unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"language": "ko", "cloud_client_id": "x", "cloud_encrypt": true}"#).unwrap();
        std::fs::create_dir_all(dir.path().join(IMAGES)).unwrap();
        std::fs::write(dir.path().join(IMAGES).join("a1.png"), b"png").unwrap();
        dir
    }

    #[test]
    fn collects_files_images_and_used_passwords_only() {
        let dir = config(&["m1"]);
        let store = Store::default();
        store.store("auto-macro-m1-password", "pw").unwrap();
        store.store("unrelated", "x").unwrap();
        let snapshot = Snapshot::collect(dir.path(), Some(&store)).unwrap();
        assert_eq!(snapshot.files.keys().collect::<Vec<_>>(), ["library.json", "settings.json"]);
        assert!(!snapshot.files["settings.json"].contains("cloud_"));
        assert_eq!(snapshot.images["a1.png"], STANDARD.encode(b"png"));
        assert_eq!(snapshot.secrets.into_iter().collect::<Vec<_>>(), [("auto-macro-m1-password".to_string(), "pw".to_string())]);
        assert!(Snapshot::collect(dir.path(), None).unwrap().secrets.is_empty());
        assert!(!Snapshot::collect(dir.path(), None).unwrap().is_empty());
        assert!(Snapshot::collect(config(&[]).path(), None).unwrap().is_empty());
    }

    #[test]
    fn applying_keeps_local_settings_and_backs_up() {
        let from = config(&["m1", "m2"]);
        let store = Store::default();
        store.store("auto-macro-m2-password", "pw2").unwrap();
        let mut snapshot = Snapshot::collect(from.path(), Some(&store)).unwrap();
        snapshot.files.insert("settings.json".into(), r#"{"language": "en", "cloud_client_id": "remote"}"#.into());
        let to = config(&[]);
        let backup = to.path().join("backup");
        let here = Store::default();
        snapshot.apply(to.path(), &backup, Some(&here)).unwrap();
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(to.path().join("settings.json")).unwrap()).unwrap();
        assert_eq!(settings, json!({"language": "en", "cloud_client_id": "x", "cloud_encrypt": true}));
        assert!(std::fs::read_to_string(to.path().join("library.json")).unwrap().contains("m2"));
        assert!(!std::fs::read_to_string(backup.join("library.json")).unwrap().contains("m2"));
        assert_eq!(here.get("auto-macro-m2-password").unwrap(), "pw2");
        let mut bad = snapshot.clone();
        bad.files.insert("library.json".into(), "{".into());
        assert!(bad.apply(to.path(), &backup, None).is_err());
        bad = snapshot;
        bad.images.insert("../x.png".into(), String::new());
        assert!(bad.apply(to.path(), &backup, None).is_err());
    }

    #[test]
    fn the_passphrase_locks_the_file() {
        let snapshot = Snapshot::collect(config(&["m1"]).path(), None).unwrap();
        let plain = seal(&snapshot, None).unwrap();
        assert_eq!(unseal(&plain, Some("whatever")).unwrap(), Unsealed::Open { snapshot: snapshot.clone(), encrypted: false });
        let locked = seal(&snapshot, Some("correct horse")).unwrap();
        assert!(!String::from_utf8_lossy(&locked).contains("credential_key"));
        assert_eq!(unseal(&locked, None).unwrap(), Unsealed::Locked { wrong: false });
        assert_eq!(unseal(&locked, Some("wrong horse")).unwrap(), Unsealed::Locked { wrong: true });
        assert_eq!(unseal(&locked, Some("correct horse")).unwrap(), Unsealed::Open { snapshot, encrypted: true });
        assert!(unseal(b"{}", None).is_err());
    }

    #[test]
    fn syncs_one_way_and_reports_conflicts() {
        let (a, b) = (config(&["m1"]), config(&[]));
        let mut cloud = Fake::default();
        let local_a = Snapshot::collect(a.path(), None).unwrap();
        // First PC: nothing in the cloud yet.
        let step = sync(&mut cloud, &CloudState::default(), &local_a, None, false, Force::None).unwrap();
        assert_eq!(step.outcome, Outcome::Uploaded);
        let state_a = step.state;
        assert_eq!(sync(&mut cloud, &state_a, &local_a, None, false, Force::None).unwrap().outcome, Outcome::UpToDate);
        // A new PC takes the cloud copy.
        let local_b = Snapshot::collect(b.path(), None).unwrap();
        let step = sync(&mut cloud, &CloudState::default(), &local_b, None, false, Force::None).unwrap();
        assert_eq!(step.outcome, Outcome::Download(Box::new(local_a.clone())));
        let state_b = step.state;
        // A changes: it uploads; B, unchanged, downloads.
        std::fs::write(a.path().join("library.json"), json!({"version": 2, "macros": [{"id": "m1"}, {"id": "m3"}]}).to_string()).unwrap();
        let changed_a = Snapshot::collect(a.path(), None).unwrap();
        let step = sync(&mut cloud, &state_a, &changed_a, None, false, Force::None).unwrap();
        assert_eq!(step.outcome, Outcome::Uploaded);
        let state_a = step.state;
        let step = sync(&mut cloud, &state_b, &local_a, None, false, Force::None).unwrap();
        assert_eq!(step.outcome, Outcome::Download(Box::new(changed_a.clone())));
        // Both change: a conflict, until one side is forced.
        let mut other = local_a.clone();
        other.files.insert("workflows.json".into(), json!({"version": 1, "workflows": []}).to_string());
        let uploads = cloud.uploads;
        let step = sync(&mut cloud, &state_b, &other, None, false, Force::None).unwrap();
        assert_eq!(step.outcome, Outcome::Conflict(Box::new(changed_a.clone())));
        assert_eq!((step.state, cloud.uploads), (state_b.clone(), uploads));
        assert_eq!(sync(&mut cloud, &state_b, &other, None, false, Force::Upload).unwrap().outcome, Outcome::Uploaded);
        let step = sync(&mut cloud, &state_a, &changed_a, None, false, Force::Download).unwrap();
        assert_eq!(step.outcome, Outcome::Download(Box::new(other)));
    }

    #[test]
    fn a_passphrase_is_needed_once_the_cloud_copy_is_locked() {
        let local = Snapshot::collect(config(&["m1"]).path(), None).unwrap();
        let mut cloud = Fake::default();
        let first = sync(&mut cloud, &CloudState::default(), &local, None, false, Force::None).unwrap().state;
        // Turning the passphrase on uploads again, locked.
        assert_eq!(sync(&mut cloud, &first, &local, None, true, Force::None).unwrap().outcome, Outcome::Locked { wrong: false });
        let step = sync(&mut cloud, &first, &local, Some("long enough"), true, Force::None).unwrap();
        assert_eq!((step.outcome, step.state.encrypted), (Outcome::Uploaded, true));
        let fresh = Snapshot::default();
        assert_eq!(sync(&mut cloud, &CloudState::default(), &fresh, None, false, Force::None).unwrap().outcome, Outcome::Locked { wrong: false });
        assert_eq!(sync(&mut cloud, &CloudState::default(), &fresh, Some("nope nope"), false, Force::None).unwrap().outcome, Outcome::Locked { wrong: true });
        let step = sync(&mut cloud, &CloudState::default(), &fresh, Some("long enough"), false, Force::None).unwrap();
        assert_eq!((step.outcome, step.state.encrypted), (Outcome::Download(Box::new(local)), true));
    }

    #[test]
    fn google_sign_in_helpers() {
        let pkce = Pkce::new();
        assert_eq!(pkce.verifier.len(), 43);
        assert_eq!(pkce.challenge, URL_SAFE_NO_PAD.encode(Sha256::digest(pkce.verifier.as_bytes())));
        let url = auth_url("id.apps.googleusercontent.com", "http://127.0.0.1:5000", "ch", "st");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?client_id=id.apps.googleusercontent.com&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000&"));
        assert!(url.contains("scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fdrive.appdata%20openid%20email"));
        assert_eq!(redirect_code("GET /?state=st&code=4%2F0Ab HTTP/1.1", "st").unwrap().as_deref(), Some("4/0Ab"));
        assert_eq!(redirect_code("GET /favicon.ico HTTP/1.1", "st").unwrap(), None);
        assert_eq!(redirect_code("GET /?state=other&code=x HTTP/1.1", "st").unwrap(), None);
        assert!(redirect_code("GET /?state=st&error=access_denied HTTP/1.1", "st").is_err());
        let payload = URL_SAFE_NO_PAD.encode(br#"{"email":"a@b.c"}"#);
        assert_eq!(id_token_email(&format!("h.{payload}.s")).as_deref(), Some("a@b.c"));
        assert_eq!(form(&[("a b", "c&d"), ("e", "")]), "a%20b=c%26d&e=");
        assert_eq!(decode("a%2Fb+c%"), "a/b c%");
        assert_eq!(
            parse_find(br#"{"files":[{"id":"x","appProperties":{"rev":"r"}}]}"#).unwrap(),
            Some(RemoteFile { id: "x".into(), rev: "r".into() })
        );
        assert_eq!(parse_find(br#"{"files":[]}"#).unwrap(), None);
        let (kind, body) = multipart(&json!({"name": "f"}), b"DATA");
        let boundary = kind.strip_prefix("multipart/related; boundary=").unwrap();
        let text = String::from_utf8(body).unwrap();
        assert!(text.starts_with(&format!("--{boundary}\r\n")) && text.ends_with(&format!("DATA\r\n--{boundary}--\r\n")));
        assert!(find_url(DRIVE).contains("spaces=appDataFolder"));
    }
}
