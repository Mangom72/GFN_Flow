//! The control endpoint: `gfn-flow manage` and the Start menu shortcut ask the running daemon
//! to open a page. Same protocol as the Python app: a localhost port and a token in
//! runtime/picker-endpoint.json, then "<token>\n<action>".

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use gfn_core::library::atomic_write;
use serde_json::json;

fn endpoint_path() -> PathBuf {
    gfn_windows::paths::runtime_dir().join("picker-endpoint.json")
}

fn token() -> String {
    let mut bytes = [0u8; 32];
    let a = uuid_like();
    let b = uuid_like();
    bytes[..16].copy_from_slice(&a);
    bytes[16..].copy_from_slice(&b);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn uuid_like() -> [u8; 16] {
    let id = gfn_core::library::new_id();
    let mut out = [0u8; 16];
    for (index, chunk) in id.as_bytes().chunks(2).take(16).enumerate() {
        out[index] = u8::from_str_radix(std::str::from_utf8(chunk).unwrap_or("00"), 16).unwrap_or(0);
    }
    out
}

/// Listen for actions; `handle` runs on the listener thread.
pub fn serve(handle: impl Fn(String) + Send + 'static) -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let secret = token();
    atomic_write(&endpoint_path(), &json!({"port": port, "token": secret})).map_err(std::io::Error::other)?;
    std::thread::Builder::new().name("gfn-control".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buffer = Vec::new();
            let _ = (&stream).take(4096).read_to_end(&mut buffer);
            let text = String::from_utf8_lossy(&buffer).to_string();
            if let Some((given, action)) = text.split_once('\n')
                && constant_time_eq(given.as_bytes(), secret.as_bytes()) {
                    handle(action.trim().to_string());
                }
        }
    })?;
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Send `action` to the running daemon.
pub fn send(action: &str) -> std::io::Result<()> {
    let text = std::fs::read_to_string(endpoint_path())?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    let port = value["port"].as_u64().ok_or_else(|| std::io::Error::other("Invalid endpoint."))? as u16;
    let secret = value["token"].as_str().ok_or_else(|| std::io::Error::other("Invalid endpoint."))?;
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
    stream.write_all(format!("{secret}\n{action}").as_bytes())
}

/// True when a daemon (this app or the Python one) answers on the saved endpoint.
pub fn running() -> bool {
    let Ok(text) = std::fs::read_to_string(endpoint_path()) else { return false };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    let Some(port) = value["port"].as_u64() else { return false };
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port as u16)), Duration::from_millis(300)).is_ok()
}
