//! Run history (history.json): the last 100 results, without payloads or account text.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::library::atomic_write;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// "completed", "failed" or "cancelled".
    pub status: String,
    pub duration: f64,
    pub completed: u64,
    pub at: f64,
}

#[derive(Debug, Clone, Default)]
pub struct History {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
}

impl History {
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let entries = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<serde_json::Value>>(&text).ok())
            .map(|values| values.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
            .unwrap_or_default();
        History { path, entries }
    }

    pub fn record(&mut self, id: &str, name: &str, status: &str, duration: f64, completed: u64) -> Result<()> {
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        self.entries.insert(
            0,
            Entry {
                id: id.into(),
                name: name.into(),
                status: status.into(),
                duration: (duration * 100.0).round() / 100.0,
                completed,
                at,
            },
        );
        self.entries.truncate(100);
        atomic_write(&self.path, &serde_json::to_value(&self.entries)?)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}
