//! Daily scheduled runs: a normal macro with `schedule: "HH:MM"` plays once a day at that local
//! time when its game is open. Runs are remembered per day in `schedule.json` (state folder), so
//! a restart inside the window does not play it twice.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// A run may start this many minutes after its time (the game may be busy or not yet open).
pub const GRACE_MINUTES: u32 = 10;

/// Minutes after midnight of an "HH:MM" time; empty means no schedule.
pub fn parse(text: &str) -> Result<Option<u32>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let invalid = || Error::msg("Enter the daily run time as HH:MM, such as 07:30.");
    let (hour, minute) = text.split_once(':').ok_or_else(invalid)?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(hour) || minute.len() != 2 || !digits(minute) {
        return Err(invalid());
    }
    let (hour, minute): (u32, u32) = (hour.parse().map_err(|_| invalid())?, minute.parse().map_err(|_| invalid())?);
    if hour > 23 || minute > 59 {
        return Err(invalid());
    }
    Ok(Some(hour * 60 + minute))
}

/// The schedule in its saved form: "07:30".
pub fn normalize(text: &str) -> Result<String> {
    Ok(parse(text)?.map(|m| format!("{:02}:{:02}", m / 60, m % 60)).unwrap_or_default())
}

/// A local date as yyyymmdd, the key of a day's runs.
pub fn day_key(year: u16, month: u16, day: u16) -> u32 {
    u32::from(year) * 10_000 + u32::from(month) * 100 + u32::from(day)
}

/// Whether a run at `at` (minutes after midnight) is due at `now`, not yet played `today`.
pub fn due(at: u32, now: u32, last_day: Option<u32>, today: u32) -> bool {
    last_day != Some(today) && now >= at && now < at + GRACE_MINUTES
}

/// The day each scheduled macro last played.
#[derive(Debug, Default)]
pub struct Runs {
    path: PathBuf,
    days: BTreeMap<String, u32>,
}

impl Runs {
    pub fn open(path: impl AsRef<Path>) -> Runs {
        let path = path.as_ref().to_path_buf();
        let days = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Runs { path, days }
    }

    pub fn last(&self, id: &str) -> Option<u32> {
        self.days.get(id).copied()
    }

    /// Record a run and forget macros that no longer exist.
    pub fn mark(&mut self, id: &str, today: u32, existing: &[&str]) -> Result<()> {
        self.days.retain(|key, _| existing.contains(&key.as_str()));
        self.days.insert(id.to_string(), today);
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.path, serde_json::to_string_pretty(&self.days)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_as_minutes() {
        assert_eq!(parse("").unwrap(), None);
        assert_eq!(parse(" 07:30 ").unwrap(), Some(450));
        assert_eq!(parse("7:05").unwrap(), Some(425));
        assert_eq!(parse("23:59").unwrap(), Some(1439));
        for bad in ["24:00", "12:60", "12", "12:5", "ab:cd", "-1:00", "12:345", ":30"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(normalize("7:05").unwrap(), "07:05");
        assert_eq!(normalize(" ").unwrap(), "");
    }

    #[test]
    fn a_run_is_due_once_inside_its_window() {
        let today = day_key(2026, 12, 9);
        assert!(!due(450, 449, None, today));
        assert!(due(450, 450, None, today));
        assert!(due(450, 459, Some(day_key(2026, 12, 8)), today));
        assert!(!due(450, 460, None, today), "past the grace window");
        assert!(!due(450, 452, Some(today), today), "already played today");
    }

    #[test]
    fn runs_are_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/schedule.json");
        let mut runs = Runs::open(&path);
        assert_eq!(runs.last("a"), None);
        runs.mark("old", 20261208, &["old"]).unwrap();
        runs.mark("a", 20261209, &["a"]).unwrap();
        let runs = Runs::open(&path);
        assert_eq!(runs.last("a"), Some(20261209));
        assert_eq!(runs.last("old"), None, "deleted macros are forgotten");
    }
}
