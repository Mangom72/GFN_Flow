//! Cloud save in Google Drive: Google sign-in, the Drive file and one sync run.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gfn_core::cloud::{self, CloudState, Force, Remote, RemoteFile, Snapshot, Step};
use gfn_core::library::{Secrets, atomic_write};
use gfn_core::settings::Settings;
use gfn_core::{Error, Result, bail};
use gfn_windows::credentials::CredentialStore;
use gfn_windows::{http, paths};
use serde_json::Value;

const REFRESH: &str = "cloud.google-refresh";
const PASSPHRASE: &str = "cloud.passphrase";
const OLD_CLIENT_SECRET: &str = "cloud.google-client-secret";
pub const SIGNED_OUT: &str = "Google sign-in expired. Sign in again.";
pub const NO_GOOGLE_APP: &str = "This copy of GFN Flow has no Google app. Use GFN Flow from the GitHub releases for cloud save.";
const BACKUPS_KEPT: usize = 10;

/// The Google app (OAuth client) to sign in with.
#[derive(Clone)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

/// The Google app built into this copy, if its build had one (release builds do).
pub fn client() -> Option<Client> {
    let id = option_env!("GFN_FLOW_GOOGLE_CLIENT_ID").filter(|id| !id.is_empty())?;
    Some(Client { id: id.into(), secret: option_env!("GFN_FLOW_GOOGLE_CLIENT_SECRET").unwrap_or("").into() })
}

/// Earlier versions could keep a Google app of their own in Windows credentials: no longer used.
pub fn forget_own_client() {
    let _ = CredentialStore.delete(OLD_CLIENT_SECRET);
}

fn state_path() -> PathBuf {
    paths::state_dir().join("cloud.json")
}

pub fn load_state() -> CloudState {
    std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_state(state: &CloudState) -> Result<()> {
    atomic_write(&state_path(), &serde_json::to_value(state)?)
}

/// Signed in on this PC: the account is recorded here and its Google token is saved.
pub fn signed_in() -> Option<String> {
    let email = load_state().email;
    (!email.is_empty() && CredentialStore.get(REFRESH).is_ok_and(|t| !t.is_empty())).then_some(email)
}

pub fn has_passphrase() -> bool {
    CredentialStore.get(PASSPHRASE).is_ok_and(|p| !p.is_empty())
}

pub fn set_passphrase(passphrase: Option<&str>) -> Result<()> {
    match passphrase {
        Some(text) if text.chars().count() >= cloud::PASSPHRASE_MIN => CredentialStore.store(PASSPHRASE, text),
        Some(_) => bail!("Use at least 8 characters for the sync passphrase."),
        None => CredentialStore.delete(PASSPHRASE),
    }
}

fn post_form(url: &str, pairs: &[(&str, &str)]) -> Result<Value> {
    let body = cloud::form(pairs);
    let response = http::request("POST", url, &[("Content-Type", "application/x-www-form-urlencoded")], body.as_bytes(), 1_000_000)?;
    let value: Value = serde_json::from_slice(&response.body).unwrap_or_default();
    if response.status != 200 {
        match value.get("error").and_then(Value::as_str) {
            Some("invalid_grant") => bail!("{SIGNED_OUT}"),
            Some("invalid_client" | "unauthorized_client") => {
                bail!("Google did not accept the Google app in this copy. Install the latest GFN Flow from the GitHub releases.")
            }
            _ => bail!("Google sign-in failed. Try again."),
        }
    }
    Ok(value)
}

/// Answer the browser's request to the local redirect. Some(code) once Google sent one.
fn answer(mut stream: TcpStream, state: &str) -> Result<Option<String>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut request = Vec::new();
    let mut buffer = [0u8; 2048];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 16384 {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => request.extend_from_slice(&buffer[..n]),
        }
    }
    let text = String::from_utf8_lossy(&request);
    let result = cloud::redirect_code(text.lines().next().unwrap_or(""), state);
    let (status, message) = match &result {
        Ok(Some(_)) => ("200 OK", "Google 로그인을 마쳤습니다. 이 탭을 닫고 GFN Flow로 돌아가십시오.<br>Signed in. Close this tab and return to GFN Flow."),
        Ok(None) => ("404 Not Found", ""),
        Err(_) => ("200 OK", "Google 로그인을 마치지 못했습니다. GFN Flow에서 다시 시도하십시오.<br>Sign-in did not finish. Try again in GFN Flow."),
    };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>GFN Flow</title><body style=\"font-family:sans-serif;padding:3em;line-height:1.6\">{message}</body>"
    );
    let reply = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = stream.write_all(reply.as_bytes());
    result
}

/// Sign in with Google in the browser. Saves the Google token and returns the account's email.
pub fn sign_in(client: &Client, cancel: &AtomicBool) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let pkce = cloud::Pkce::new();
    let state: String = cloud::random_bytes::<16>().iter().map(|b| format!("{b:02x}")).collect();
    http::open_url(&cloud::auth_url(&client.id, &redirect, &pkce.challenge, &state))?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if cancel.load(Ordering::SeqCst) {
            bail!("Google sign-in was cancelled.");
        }
        if Instant::now() > deadline {
            bail!("Google sign-in took too long. Try again.");
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(code) = answer(stream, &state)? {
                    break code;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => return Err(error.into()),
        }
    };
    let mut pairs = vec![
        ("code", code.as_str()),
        ("client_id", client.id.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("grant_type", "authorization_code"),
        ("code_verifier", pkce.verifier.as_str()),
    ];
    if !client.secret.is_empty() {
        pairs.push(("client_secret", client.secret.as_str()));
    }
    let tokens = post_form(cloud::TOKEN_URL, &pairs)?;
    let Some(refresh) = tokens.get("refresh_token").and_then(Value::as_str) else {
        bail!("Google did not allow GFN Flow to stay signed in. Try again.");
    };
    let email = tokens.get("id_token").and_then(Value::as_str).and_then(cloud::id_token_email).unwrap_or_else(|| "Google".into());
    CredentialStore.store(REFRESH, refresh)?;
    // A new sign-in starts over: the cloud copy is compared again before anything is replaced.
    save_state(&CloudState { email: email.clone(), ..CloudState::default() })?;
    Ok(email)
}

/// Sign out: Google forgets the token, this PC forgets the account.
pub fn sign_out() {
    if let Ok(token) = CredentialStore.get(REFRESH) {
        let _ = post_form(cloud::REVOKE_URL, &[("token", &token)]);
    }
    let _ = CredentialStore.delete(REFRESH);
    let _ = std::fs::remove_file(state_path());
}

fn access_token(client: &Client) -> Result<String> {
    let refresh = CredentialStore.get(REFRESH).map_err(|_| Error::msg(SIGNED_OUT))?;
    let mut pairs = vec![("client_id", client.id.as_str()), ("refresh_token", refresh.as_str()), ("grant_type", "refresh_token")];
    if !client.secret.is_empty() {
        pairs.push(("client_secret", client.secret.as_str()));
    }
    let tokens = post_form(cloud::TOKEN_URL, &pairs)?;
    tokens.get("access_token").and_then(Value::as_str).map(str::to_string).ok_or_else(|| Error::msg(SIGNED_OUT))
}

struct Drive {
    base: String,
    token: String,
}

impl Drive {
    fn call(&self, method: &str, url: &str, content_type: Option<&str>, body: &[u8]) -> Result<Vec<u8>> {
        let authorization = format!("Bearer {}", self.token);
        let mut headers = vec![("Authorization", authorization.as_str())];
        if let Some(kind) = content_type {
            headers.push(("Content-Type", kind));
        }
        let response = http::request(method, url, &headers, body, 200_000_000)?;
        match response.status {
            200..=299 => Ok(response.body),
            401 => bail!("{SIGNED_OUT}"),
            403 if String::from_utf8_lossy(&response.body).contains("SERVICE_DISABLED")
                || String::from_utf8_lossy(&response.body).contains("accessNotConfigured") =>
            {
                bail!("Google Drive is not turned on for the Google app in this copy.")
            }
            403 => bail!("Google Drive refused the request. Sign out and sign in again."),
            _ => bail!("Google Drive did not answer as expected."),
        }
    }
}

impl Remote for Drive {
    fn find(&mut self) -> Result<Option<RemoteFile>> {
        cloud::parse_find(&self.call("GET", &cloud::find_url(&self.base), None, &[])?)
    }

    fn download(&mut self, id: &str) -> Result<Vec<u8>> {
        self.call("GET", &format!("{}/drive/v3/files/{}?alt=media", self.base, cloud::encode(id)), None, &[])
    }

    fn upload(&mut self, id: Option<&str>, body: &[u8], rev: &str) -> Result<String> {
        let (method, url, metadata) = cloud::upload_request(&self.base, id, rev);
        let (kind, content) = cloud::multipart(&metadata, body);
        let answer: Value = serde_json::from_slice(&self.call(method, &url, Some(&kind), &content)?)?;
        answer.get("id").and_then(Value::as_str).map(str::to_string).ok_or_else(|| Error::msg("Google Drive did not answer as expected."))
    }
}

fn secrets(include: bool) -> Option<&'static dyn Secrets> {
    include.then_some(&CredentialStore as &dyn Secrets)
}

/// One sync. Ok(None): this PC did not change and the cloud need not be checked yet.
pub fn run(settings: &Settings, force: Force, check_cloud: bool) -> Result<Option<Step>> {
    let state = load_state();
    let local = Snapshot::collect(&paths::config_dir(), secrets(settings.bool("cloud_secrets")))?;
    let encrypt = settings.bool("cloud_encrypt");
    if force == Force::None && !check_cloud && !state.rev.is_empty() && local.hash() == state.hash && encrypt == state.encrypted {
        return Ok(None);
    }
    let Some(client) = client() else { bail!("{NO_GOOGLE_APP}") };
    let mut drive = Drive { base: cloud::DRIVE.into(), token: access_token(&client)? };
    let passphrase = CredentialStore.get(PASSPHRASE).ok().filter(|p| !p.is_empty());
    cloud::sync(&mut drive, &state, &local, passphrase.as_deref(), encrypt, force).map(Some)
}

/// The hash of this PC's content now, to see whether it changed while a sync ran.
pub fn local_hash(settings: &Settings) -> Option<String> {
    Snapshot::collect(&paths::config_dir(), secrets(settings.bool("cloud_secrets"))).ok().map(|s| s.hash())
}

fn backup_root() -> PathBuf {
    paths::state_dir().join("cloud-backup")
}

fn stamp() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn prune_backups() {
    let Ok(entries) = std::fs::read_dir(backup_root()) else { return };
    let mut names: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    names.sort();
    while names.len() > BACKUPS_KEPT {
        let old = names.remove(0);
        let _ = if old.is_dir() { std::fs::remove_dir_all(&old) } else { std::fs::remove_file(&old) };
    }
}

/// Use the cloud copy here. This PC's files are copied to a backup folder first.
pub fn apply(snapshot: &Snapshot, include_secrets: bool) -> Result<()> {
    let backup = backup_root().join(format!("{}-this-pc", stamp()));
    snapshot.apply(&paths::config_dir(), &backup, secrets(include_secrets))?;
    prune_backups();
    Ok(())
}

/// Before this PC's copy replaces the cloud copy, keep the cloud copy here (without passwords).
pub fn keep_cloud_copy(snapshot: &Snapshot) -> Result<()> {
    let mut copy = snapshot.clone();
    copy.secrets.clear();
    atomic_write(&backup_root().join(format!("{}-cloud.json", stamp())), &serde_json::to_value(copy)?)?;
    prune_backups();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gfn_core::cloud::{CloudState, Outcome};
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    /// The file a pretend Drive holds: (rev, body).
    type Held = Arc<Mutex<Option<(String, Vec<u8>)>>>;

    fn read_request(stream: &mut TcpStream) -> (String, BTreeMap<String, String>, Vec<u8>) {
        let mut data = Vec::new();
        let mut buffer = [0u8; 65536];
        let end = loop {
            let n = stream.read(&mut buffer).unwrap();
            data.extend_from_slice(&buffer[..n]);
            if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let head = String::from_utf8_lossy(&data[..end]).into_owned();
        let mut lines = head.split("\r\n");
        let line = lines.next().unwrap().to_string();
        let headers: BTreeMap<String, String> =
            lines.filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.to_lowercase(), v.to_string())).collect();
        let length: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        while data.len() < end + length {
            let n = stream.read(&mut buffer).unwrap();
            data.extend_from_slice(&buffer[..n]);
        }
        (line, headers, data[end..end + length].to_vec())
    }

    /// The parts of a multipart/related body.
    fn parts(kind: &str, body: &[u8]) -> Vec<Vec<u8>> {
        let boundary = format!("--{}", kind.split("boundary=").nth(1).unwrap());
        let text = body.to_vec();
        let mut out = Vec::new();
        let marker = boundary.as_bytes();
        let positions: Vec<usize> = (0..text.len()).filter(|&i| text[i..].starts_with(marker)).collect();
        for pair in positions.windows(2) {
            let part = &text[pair[0] + marker.len() + 2..pair[1] - 2];
            let start = part.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            out.push(part[start..].to_vec());
        }
        out
    }

    fn fake_drive(held: Held) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let (line, headers, body) = read_request(&mut stream);
                assert_eq!(headers.get("authorization").map(String::as_str), Some("Bearer token"));
                let target = line.split(' ').nth(1).unwrap().to_string();
                let answer: Vec<u8> = if line.starts_with("GET /drive/v3/files?") {
                    assert!(target.contains("spaces=appDataFolder"));
                    let files: Vec<Value> = held.lock().unwrap().iter().map(|(rev, _)| json!({"id": "f1", "appProperties": {"rev": rev}})).collect();
                    json!({"files": files}).to_string().into_bytes()
                } else if line.starts_with("GET /drive/v3/files/f1?alt=media") {
                    held.lock().unwrap().as_ref().unwrap().1.clone()
                } else {
                    assert!(line.starts_with("POST /upload/drive/v3/files?uploadType=multipart") || line.starts_with("PATCH /upload/drive/v3/files/f1?uploadType=multipart"));
                    let parts = parts(&headers["content-type"], &body);
                    let metadata: Value = serde_json::from_slice(&parts[0]).unwrap();
                    if line.starts_with("POST") {
                        assert_eq!((&metadata["name"], &metadata["parents"]), (&json!(cloud::FILE_NAME), &json!(["appDataFolder"])));
                    }
                    let rev = metadata["appProperties"]["rev"].as_str().unwrap().to_string();
                    *held.lock().unwrap() = Some((rev, parts[1].clone()));
                    br#"{"id": "f1"}"#.to_vec()
                };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", answer.len());
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&answer).unwrap();
                // Close gently: dropping the socket at once can reset it before the client has read
                // the answer, which made the test fail now and then on a busy PC.
                let _ = stream.shutdown(std::net::Shutdown::Write);
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut rest = [0u8; 256];
                while matches!(stream.read(&mut rest), Ok(n) if n > 0) {}
            }
        });
        base
    }

    #[test]
    fn saves_and_reads_back_through_the_drive_requests() {
        let held: Held = Arc::default();
        let mut drive = Drive { base: fake_drive(held.clone()), token: "token".into() };
        let mut local = Snapshot::default();
        local.files.insert("library.json".into(), json!({"macros": [{"id": "m1"}]}).to_string());
        local.secrets.insert("auto-macro-m1-password".into(), "plain-password-text".into());
        local.images.insert("a.png".into(), "AAEC".into());
        let step = cloud::sync(&mut drive, &CloudState::default(), &local, Some("long enough"), true, Force::None).unwrap();
        assert_eq!(step.outcome, Outcome::Uploaded);
        assert!(!String::from_utf8_lossy(&held.lock().unwrap().as_ref().unwrap().1).contains("plain-password-text"));
        // Another PC with the passphrase gets everything back.
        let fresh = Snapshot::default();
        let step2 = cloud::sync(&mut drive, &CloudState::default(), &fresh, Some("long enough"), false, Force::None).unwrap();
        assert_eq!(step2.outcome, Outcome::Download(Box::new(local.clone())));
        assert_eq!(cloud::sync(&mut drive, &step.state, &local, Some("long enough"), true, Force::None).unwrap().outcome, Outcome::UpToDate);
        // A change here replaces the file (PATCH).
        local.files.insert("settings.json".into(), "{}".into());
        assert_eq!(cloud::sync(&mut drive, &step.state, &local, Some("long enough"), true, Force::None).unwrap().outcome, Outcome::Uploaded);
    }
}
