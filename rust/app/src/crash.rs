//! Crash log: a panic anywhere is appended to `%LOCALAPPDATA%\MacroStudioNative\crash.log`
//! with its thread, place and backtrace, so a hang or a closed window leaves a trace to read.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The log keeps its last 256 KiB; older reports are dropped when it grows past that.
const LIMIT: u64 = 256 * 1024;

pub fn path() -> PathBuf {
    let state = gfn_windows::paths::state_dir();
    state.parent().map(|p| p.join("crash.log")).unwrap_or_else(|| state.join("crash.log"))
}

/// UTC "YYYY-MM-DD HH:MM:SS" without a date crate.
fn timestamp(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil-from-days (Howard Hinnant).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The report text of one panic.
pub fn report(thread: &str, info: &std::panic::PanicHookInfo<'_>, backtrace: &str, secs: u64) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into());
    let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
    format!(
        "=== {} · GFN Flow {} · thread '{thread}' ===\n{message}\nat {place}\n{backtrace}\n",
        timestamp(secs),
        env!("CARGO_PKG_VERSION")
    )
}

fn append(text: &str) {
    let path = path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Trim to the newest half once the log is over its limit.
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT)
        && let Ok(old) = std::fs::read(&path)
    {
        let keep = &old[old.len() - (LIMIT as usize / 2)..];
        let start = keep.windows(4).position(|w| w == b"=== ").unwrap_or(0);
        let _ = std::fs::write(&path, &keep[start..]);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = file.write_all(text.as_bytes());
    }
}

/// Installs the hook; the default one still prints to stderr afterwards.
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed").to_string();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        append(&report(&name, info, &backtrace, secs));
        default(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_civil_dates() {
        assert_eq!(timestamp(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(timestamp(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(timestamp(1_796_774_400 + 3661), "2026-12-09 01:01:01 UTC");
    }

    #[test]
    fn a_panic_is_logged() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: the only test that reads or writes the environment.
        unsafe { std::env::set_var("GFN_FLOW_STATE", dir.path().join("state")) };
        install();
        let result = std::thread::Builder::new().name("worker".into()).spawn(|| panic!("boom 42")).unwrap().join();
        assert!(result.is_err());
        let log = std::fs::read_to_string(dir.path().join("crash.log")).unwrap();
        assert!(log.contains("thread 'worker'") && log.contains("boom 42") && log.contains("crash.rs"), "{log}");
    }
}
