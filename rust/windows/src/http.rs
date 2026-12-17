//! HTTP requests through WinHTTP, which uses the Windows proxy and certificate settings.

use gfn_core::{Error, Result, bail};
use windows_sys::Win32::Networking::WinHttp::*;

use crate::wide;

struct Internet(*mut core::ffi::c_void);

impl Drop for Internet {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
}

/// Split "https://host[:port]/path?query" into (secure, host, port, path).
fn parts(url: &str) -> Result<(bool, String, u16, String)> {
    let (secure, rest) = match url.split_once("://") {
        Some(("https", rest)) => (true, rest),
        Some(("http", rest)) => (false, rest),
        _ => bail!("Unsupported address."),
    };
    let (authority, path) = rest.find('/').map(|i| (&rest[..i], &rest[i..])).unwrap_or((rest, "/"));
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| Error::msg("Unsupported address."))?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() || (!secure && host != "127.0.0.1" && host != "localhost") {
        bail!("Unsupported address.");
    }
    Ok((secure, host.to_string(), port, path.to_string()))
}

/// Send one request and read the answer, at most `limit` bytes. Plain HTTP only reaches this PC.
pub fn request(method: &str, url: &str, headers: &[(&str, &str)], body: &[u8], limit: usize) -> Result<Response> {
    const FAILED: &str = "The server could not be reached. Check the internet connection.";
    let (secure, host, port, path) = parts(url)?;
    let handle = |raw: *mut core::ffi::c_void| if raw.is_null() { Err(Error::msg(FAILED)) } else { Ok(Internet(raw)) };
    let check = |ok: i32| if ok == 0 { Err(Error::msg(FAILED)) } else { Ok(()) };
    let (agent, host, verb, path) = (wide("GFN Flow"), wide(&host), wide(method), wide(&path));
    let header_text: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let header_wide = wide(&header_text);
    let mut out = Vec::new();
    unsafe {
        let session = handle(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0))?;
        check(WinHttpSetTimeouts(session.0, 15000, 15000, 30000, 30000))?;
        let server = handle(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let request = handle(WinHttpOpenRequest(
            server.0,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 },
        ))?;
        let (header_pointer, header_length) =
            if header_text.is_empty() { (std::ptr::null(), 0) } else { (header_wide.as_ptr(), u32::MAX) };
        check(WinHttpSendRequest(
            request.0,
            header_pointer,
            header_length,
            body.as_ptr().cast(),
            body.len() as u32,
            body.len() as u32,
            0,
        ))?;
        check(WinHttpReceiveResponse(request.0, std::ptr::null_mut()))?;
        let (mut status, mut size) = (0u32, 4u32);
        check(WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &mut size,
            std::ptr::null_mut(),
        ))?;
        let mut buffer = [0u8; 16384];
        loop {
            let mut count = 0u32;
            check(WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut count))?;
            if count == 0 {
                break;
            }
            out.extend_from_slice(&buffer[..count as usize]);
            if out.len() > limit {
                bail!("The server sent too much data.");
            }
        }
        Ok(Response { status, body: out })
    }
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !url.starts_with("https://") {
        bail!("Unsupported address.");
    }
    let (verb, target) = (wide("open"), wide(url));
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    if (result as isize) <= 32 {
        bail!("The browser could not be opened.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn splits_addresses() {
        assert_eq!(parts("https://a.com/x?y=1").unwrap(), (true, "a.com".into(), 443, "/x?y=1".into()));
        assert_eq!(parts("http://127.0.0.1:8080").unwrap(), (false, "127.0.0.1".into(), 8080, "/".into()));
        assert!(parts("http://example.com/").is_err());
        assert!(parts("ftp://a.com/").is_err());
    }

    #[test]
    fn sends_a_body_and_reads_the_answer() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            let mut buffer = [0u8; 4096];
            while !String::from_utf8_lossy(&received).contains("hello") {
                let n = stream.read(&mut buffer).unwrap();
                received.extend_from_slice(&buffer[..n]);
            }
            stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
            String::from_utf8_lossy(&received).into_owned()
        });
        let response = request("POST", &format!("http://127.0.0.1:{port}/p?q=1"), &[("X-Test", "1")], b"hello", 100).unwrap();
        assert_eq!((response.status, response.body), (201, b"ok".to_vec()));
        let received = server.join().unwrap();
        assert!(received.starts_with("POST /p?q=1 HTTP/1.1\r\n") && received.contains("X-Test: 1\r\n"));
    }
}
