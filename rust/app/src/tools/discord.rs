//! Discord Rich Presence over the local pipe of the Discord app, and Discord's public game list.
//!
//! Each message is an opcode and a length (both u32, little endian) followed by JSON. Discord
//! clears the status by itself when the pipe closes.

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use gfn_core::discord::{Catalog, Presence, Titles, pair_titles, titles_page, titles_query};
use gfn_core::{Result, bail};
use serde_json::{Value, json};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;

const PIPE: &str = r"\\.\pipe\discord-ipc-";
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;
const MESSAGE_LIMIT: usize = 1 << 20;
const ANSWER: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(15);
/// SECURITY_IDENTIFICATION: the program behind the pipe may not act as this user.
const IDENTIFICATION: u32 = 0x0001_0000;

const LIST_HOST: &str = "discord.com";
const LIST_PATH: &str = "/api/v10/applications/detectable";
const LIST_LIMIT: usize = 64 << 20;
const LIST_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// The public list behind NVIDIA's web page of GFN games.
const TITLES_URL: &str = "https://api-prod.nvidia.com/services/gfngames/v1/gameList";
const TITLES_LIMIT: usize = 8 << 20;
const TITLES_PAGES: usize = 30;
/// A saved copy without the wanted title is replaced after this long: the game may be new.
const TITLES_AGE: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Cleared,
    /// Discord shows this game.
    Shown(String),
    NotRunning,
    /// Discord does not know the application ID, or refused the status.
    Refused,
}

/// Sends the latest status from a thread of its own, so a slow Discord never blocks the app.
pub struct Discord {
    sender: Sender<Option<Presence>>,
    last: Option<Presence>,
}

impl Discord {
    pub fn start(report: impl Fn(Status) + Send + 'static) -> Self {
        let (sender, receiver) = channel();
        // Test runs name another pipe, so they never change the real status.
        let pipe = std::env::var("GFN_FLOW_DISCORD_PIPE").unwrap_or_else(|_| PIPE.into());
        let _ = std::thread::Builder::new().name("gfn-discord".into()).spawn(move || serve(&pipe, &receiver, RETRY, &report));
        Discord { sender, last: None }
    }

    pub fn show(&mut self, presence: Option<Presence>) {
        if self.last != presence {
            self.last = presence.clone();
            let _ = self.sender.send(presence);
        }
    }
}

fn serve(pipe: &str, receiver: &Receiver<Option<Presence>>, retry: Duration, report: &dyn Fn(Status)) {
    let mut wanted: Option<Presence> = None;
    let mut sent: Option<Presence> = None;
    let mut link: Option<(String, Link)> = None;
    let mut next_try = Instant::now();
    // What was reported since the last request: each request gets an answer, repeats do not.
    let mut last = Some(Status::Cleared);
    loop {
        match receiver.recv_timeout(Duration::from_secs(1).min(retry)) {
            Ok(presence) => {
                wanted = receiver.try_iter().last().unwrap_or(presence);
                next_try = Instant::now();
                last = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let status = match &wanted {
            None => {
                // Closing the pipe clears the status.
                link = None;
                sent = None;
                Some(Status::Cleared)
            }
            Some(presence) => {
                if link.as_ref().is_some_and(|(id, _)| *id != presence.client_id) {
                    link = None;
                }
                if let Some((_, open)) = &mut link
                    && open.pump().is_err()
                {
                    link = None; // Discord was closed or restarted.
                }
                if link.is_none() {
                    sent = None;
                }
                if sent.as_ref() == Some(presence) {
                    Some(Status::Shown(presence.name.clone()))
                } else if Instant::now() < next_try {
                    None
                } else {
                    let result = match link.take() {
                        Some((_, open)) => Ok(open),
                        None => Link::open(pipe, &presence.client_id),
                    }
                    .and_then(|mut open| open.set_activity(presence.activity()).map(|_| open));
                    match result {
                        Ok(open) => {
                            link = Some((presence.client_id.clone(), open));
                            sent = Some(presence.clone());
                            Some(Status::Shown(presence.name.clone()))
                        }
                        Err(status) => {
                            next_try = Instant::now() + retry;
                            Some(status)
                        }
                    }
                }
            }
        };
        if let Some(status) = status
            && last.as_ref() != Some(&status)
        {
            last = Some(status.clone());
            report(status);
        }
    }
}

struct Link {
    pipe: File,
    count: u64,
}

impl Link {
    fn open(prefix: &str, client_id: &str) -> std::result::Result<Link, Status> {
        for index in 0..10 {
            let Ok(pipe) = File::options().read(true).write(true).security_qos_flags(IDENTIFICATION).open(format!("{prefix}{index}")) else { continue };
            let mut link = Link { pipe, count: 0 };
            link.send(HANDSHAKE, &json!({"v": 1, "client_id": client_id}))?;
            let ready = link.answer(|m| m["evt"] == "READY" || m["evt"] == "ERROR")?;
            return if ready["evt"] == "READY" { Ok(link) } else { Err(Status::Refused) };
        }
        Err(Status::NotRunning)
    }

    fn set_activity(&mut self, activity: Value) -> std::result::Result<(), Status> {
        self.count += 1;
        let nonce = format!("{}-{}", std::process::id(), self.count);
        self.send(FRAME, &json!({"cmd": "SET_ACTIVITY", "args": {"pid": std::process::id(), "activity": activity}, "nonce": nonce}))?;
        let answer = self.answer(|m| m["nonce"] == nonce.as_str())?;
        if answer["evt"] == "ERROR" { Err(Status::Refused) } else { Ok(()) }
    }

    /// Answer pings and notice a closed pipe.
    fn pump(&mut self) -> std::result::Result<(), Status> {
        while self.available()? > 0 {
            self.receive(Instant::now() + ANSWER)?;
        }
        Ok(())
    }

    fn answer(&mut self, wanted: impl Fn(&Value) -> bool) -> std::result::Result<Value, Status> {
        let deadline = Instant::now() + ANSWER;
        loop {
            if let Some(message) = self.receive(deadline)?
                && wanted(&message)
            {
                return Ok(message);
            }
        }
    }

    /// The next message, or None for a ping, which is answered here.
    fn receive(&mut self, deadline: Instant) -> std::result::Result<Option<Value>, Status> {
        let header = self.read(8, deadline)?;
        let word = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
        let (opcode, length) = (word(0), word(4) as usize);
        if length > MESSAGE_LIMIT {
            return Err(Status::NotRunning);
        }
        let body = self.read(length, deadline)?;
        let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match opcode {
            FRAME => Ok(Some(value)),
            PING => self.send(PONG, &value).map(|_| None),
            CLOSE => Err(Status::Refused),
            _ => Ok(None),
        }
    }

    fn send(&mut self, opcode: u32, value: &Value) -> std::result::Result<(), Status> {
        let body = value.to_string();
        let mut message = Vec::with_capacity(8 + body.len());
        message.extend_from_slice(&opcode.to_le_bytes());
        message.extend_from_slice(&(body.len() as u32).to_le_bytes());
        message.extend_from_slice(body.as_bytes());
        self.pipe.write_all(&message).map_err(|_| Status::NotRunning)
    }

    fn available(&self) -> std::result::Result<usize, Status> {
        let mut count = 0u32;
        let ok = unsafe {
            PeekNamedPipe(self.pipe.as_raw_handle(), std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut count, std::ptr::null_mut())
        };
        if ok == 0 { Err(Status::NotRunning) } else { Ok(count as usize) }
    }

    /// Read exactly `length` bytes without waiting past `deadline`.
    fn read(&mut self, length: usize, deadline: Instant) -> std::result::Result<Vec<u8>, Status> {
        let mut bytes = vec![0u8; length];
        let mut done = 0;
        while done < length {
            let ready = self.available()?.min(length - done);
            if ready == 0 {
                if Instant::now() >= deadline {
                    return Err(Status::NotRunning);
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            done += self.pipe.read(&mut bytes[done..done + ready]).map_err(|_| Status::NotRunning)?;
        }
        Ok(bytes)
    }
}

// ----- the game list -----

fn list_path() -> PathBuf {
    gfn_windows::paths::state_dir().join("discord-games.json")
}

fn titles_path() -> PathBuf {
    gfn_windows::paths::state_dir().join("gfn-titles.json")
}

fn younger(path: &Path, limit: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age < limit))
}

/// `catalog` with GFN's Korean titles, to recognize the window title `wanted`: from the saved
/// copy, or downloaded when that copy is old or does not have the title.
pub fn load_titles(catalog: &Catalog, wanted: &str) -> Result<Catalog> {
    let path = titles_path();
    let saved = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Titles>(&bytes).ok());
    let saved = saved.map(|titles| catalog.with_titles(&titles));
    if let Some(known) = &saved
        && younger(&path, if known.knows_title(wanted) { LIST_AGE } else { TITLES_AGE })
    {
        return Ok(known.clone());
    }
    match download_titles() {
        Ok(titles) => {
            if let Ok(text) = serde_json::to_vec(&titles) {
                let _ = std::fs::create_dir_all(gfn_windows::paths::state_dir());
                let _ = std::fs::write(&path, text);
            }
            Ok(catalog.with_titles(&titles))
        }
        Err(error) => saved.filter(|known| known.knows_title(wanted)).ok_or(error),
    }
}

fn download_titles() -> Result<Titles> {
    let list = |language: &str| -> Result<Titles> {
        let (mut all, mut after) = (Titles::new(), String::new());
        for _ in 0..TITLES_PAGES {
            let query = titles_query(language, &after);
            let answer = gfn_windows::http::request("POST", TITLES_URL, &[("Content-Type", "application/json")], query.as_bytes(), TITLES_LIMIT)?;
            if answer.status != 200 {
                bail!("GFN's game list could not be downloaded.");
            }
            let (games, next) = titles_page(&answer.body)?;
            all.extend(games);
            match next {
                Some(cursor) => after = cursor,
                None => break,
            }
        }
        Ok(all)
    };
    let titles = pair_titles(list("ko_KR")?, list("en_US")?);
    if titles.is_empty() {
        bail!("GFN's game list could not be read.");
    }
    Ok(titles)
}

/// Discord's game list: the saved copy for a week, then a new one. An old copy is used while
/// Discord cannot be reached.
pub fn load_catalog() -> Result<Catalog> {
    let path = list_path();
    let saved = std::fs::read(&path).ok().and_then(|bytes| Catalog::parse(&bytes).ok());
    if let (Some(catalog), true) = (&saved, younger(&path, LIST_AGE)) {
        return Ok(Catalog::new(catalog.games().to_vec()));
    }
    match download() {
        Ok(catalog) => {
            // Only what the app uses: names, IDs and icons.
            if let Ok(text) = serde_json::to_vec(catalog.games()) {
                let _ = std::fs::create_dir_all(gfn_windows::paths::state_dir());
                let _ = std::fs::write(&path, text);
            }
            Ok(catalog)
        }
        Err(error) => saved.ok_or(error),
    }
}

fn download() -> Result<Catalog> {
    let Ok(bytes) = gfn_vpn::net::https_get(LIST_HOST, LIST_PATH, LIST_LIMIT) else {
        bail!("Discord's game list could not be downloaded.");
    };
    Catalog::parse(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW};

    fn presence(id: &str, name: &str) -> Presence {
        Presence { client_id: id.into(), name: name.into(), icon: None, start: 7 }
    }

    /// One connection to a pretend Discord.
    fn server(name: &str) -> File {
        let name = gfn_windows::wide(&format!("{name}0"));
        // PIPE_ACCESS_DUPLEX, byte mode, waiting.
        let handle = unsafe { CreateNamedPipeW(name.as_ptr(), 3, 0, 4, 4096, 4096, 0, std::ptr::null()) };
        assert!(handle as isize != -1);
        File::from(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    fn accept(pipe: &File) {
        unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) };
    }

    fn receive(pipe: &mut File) -> Option<(u32, Value)> {
        let mut header = [0u8; 8];
        pipe.read_exact(&mut header).ok()?;
        let mut body = vec![0u8; u32::from_le_bytes(header[4..].try_into().unwrap()) as usize];
        pipe.read_exact(&mut body).ok()?;
        Some((u32::from_le_bytes(header[..4].try_into().unwrap()), serde_json::from_slice(&body).unwrap()))
    }

    fn send(pipe: &mut File, opcode: u32, value: &Value) {
        let body = value.to_string();
        let mut message = opcode.to_le_bytes().to_vec();
        message.extend((body.len() as u32).to_le_bytes());
        message.extend(body.as_bytes());
        pipe.write_all(&message).unwrap();
    }

    fn start(name: &str) -> (Sender<Option<Presence>>, Receiver<Status>) {
        let (sender, receiver) = channel();
        let (report, statuses) = channel();
        let name = name.to_string();
        std::thread::spawn(move || {
            serve(&name, &receiver, Duration::from_millis(100), &move |s| {
                let _ = report.send(s);
            })
        });
        (sender, statuses)
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn shows_a_game_switches_ids_and_clears() {
        let name = format!(r"\\.\pipe\gfn-flow-test-{}-a-", std::process::id());
        let (sender, statuses) = start(&name);
        sender.send(Some(presence("1", "First"))).unwrap();
        assert_eq!(statuses.recv_timeout(WAIT).unwrap(), Status::NotRunning);
        let mut pipe = server(&name);
        accept(&pipe);
        assert_eq!(receive(&mut pipe).unwrap(), (HANDSHAKE, json!({"v": 1, "client_id": "1"})));
        send(&mut pipe, PING, &json!({"n": 1}));
        send(&mut pipe, FRAME, &json!({"cmd": "DISPATCH", "evt": "READY", "data": {}}));
        assert_eq!(receive(&mut pipe).unwrap(), (PONG, json!({"n": 1})));
        let (_, request) = receive(&mut pipe).unwrap();
        assert_eq!(request["cmd"], "SET_ACTIVITY");
        assert_eq!(request["args"]["pid"], std::process::id());
        assert_eq!(request["args"]["activity"], json!({"name": "First", "type": 0, "timestamps": {"start": 7}}));
        send(&mut pipe, FRAME, &json!({"cmd": "SET_ACTIVITY", "evt": null, "nonce": request["nonce"]}));
        assert_eq!(statuses.recv_timeout(WAIT).unwrap(), Status::Shown("First".into()));

        // Another game's ID needs a connection of its own; the first one closes.
        let mut second = server(&name);
        sender.send(Some(presence("2", "Second"))).unwrap();
        assert!(receive(&mut pipe).is_none());
        accept(&second);
        assert_eq!(receive(&mut second).unwrap().1["client_id"], "2");
        send(&mut second, FRAME, &json!({"cmd": "DISPATCH", "evt": "READY"}));
        let (_, request) = receive(&mut second).unwrap();
        send(&mut second, FRAME, &json!({"evt": null, "nonce": request["nonce"]}));
        assert_eq!(statuses.recv_timeout(WAIT).unwrap(), Status::Shown("Second".into()));

        sender.send(None).unwrap();
        assert!(receive(&mut second).is_none());
        assert_eq!(statuses.recv_timeout(WAIT).unwrap(), Status::Cleared);
    }

    #[test]
    fn reports_a_refused_id_and_reconnects() {
        let name = format!(r"\\.\pipe\gfn-flow-test-{}-b-", std::process::id());
        let mut pipe = server(&name);
        let (sender, statuses) = start(&name);
        sender.send(Some(presence("1", "Game"))).unwrap();
        accept(&pipe);
        receive(&mut pipe).unwrap();
        let mut next = server(&name);
        send(&mut pipe, CLOSE, &json!({"code": 4000, "message": "Invalid Client ID"}));
        assert_eq!(statuses.recv_timeout(WAIT).unwrap(), Status::Refused);
        drop(pipe);
        accept(&next);
        receive(&mut next).unwrap();
        send(&mut next, FRAME, &json!({"evt": "READY"}));
        let (_, request) = receive(&mut next).unwrap();
        send(&mut next, FRAME, &json!({"evt": null, "nonce": request["nonce"]}));
        assert_eq!(statuses.recv_timeout(WAIT).unwrap(), Status::Shown("Game".into()));
        // Discord restarts.
        drop(next);
        assert_eq!(statuses.recv_timeout(WAIT).unwrap(), Status::NotRunning);
    }

    /// Reads Discord's real list and connects to the running Discord without setting a status.
    #[test]
    #[ignore = "needs the network and a running Discord"]
    fn live_list_and_connection() {
        let started = Instant::now();
        let catalog = download().unwrap();
        println!("{} games in {:.1}s", catalog.games().len(), started.elapsed().as_secs_f64());
        for name in ["Honkai: Star Rail", "Zenless Zone Zero", "Wuthering Waves", "Neverness to Everness", "Different Strokes"] {
            let game = catalog.find(name).unwrap_or_else(|| panic!("{name} is not listed"));
            println!("{name} -> {} {} icon {}", game.name, game.id, game.icon().is_some());
        }
        let started = Instant::now();
        let titles = download_titles().unwrap();
        println!("{} Korean titles in {:.1}s", titles.len(), started.elapsed().as_secs_f64());
        let korean = catalog.with_titles(&titles);
        for name in ["젠레스 존 제로", "사이버펑크 2077", "콜 오브 듀티®", "Palworld / 팰월드"] {
            println!("{name} -> {:?}", korean.find(name).map(|g| &g.name));
        }
        assert_eq!(korean.find("젠레스 존 제로").unwrap().name, "Zenless Zone Zero");
        let id = &catalog.find("Wuthering Waves").unwrap().id;
        assert!(Link::open(PIPE, id).is_ok());
        assert_eq!(Link::open(PIPE, "100000000000000001").err(), Some(Status::Refused));
    }
}
