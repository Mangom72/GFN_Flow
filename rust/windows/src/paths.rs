//! Data locations shared with the Python app. GFN_FLOW_CONFIG / GFN_FLOW_STATE override
//! them, so a test run never touches the user's real data.

use std::path::PathBuf;

fn env_dir(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_default()
}

/// %APPDATA%\MacroStudioNative: library.json, settings.json, history.json, profiles.ini.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("GFN_FLOW_CONFIG") {
        return dir.into();
    }
    env_dir("APPDATA").join("MacroStudioNative")
}

/// %LOCALAPPDATA%\MacroStudioNative\state: sessions.json, playback.json, vpn reports.
pub fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("GFN_FLOW_STATE") {
        return dir.into();
    }
    env_dir("LOCALAPPDATA").join("MacroStudioNative").join("state")
}

/// A short tag for a run with its own data folder (GFN_FLOW_STATE set: a dev or test run). It
/// keeps that run's daemon lock and Windows credentials apart from the installed app's.
pub fn separate_tag() -> Option<String> {
    use std::hash::{Hash, Hasher};
    let dir = std::env::var_os("GFN_FLOW_STATE")?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    dir.hash(&mut hasher);
    Some(format!("{:016x}", hasher.finish()))
}

/// %LOCALAPPDATA%\MacroStudioNative\runtime: the control endpoint.
pub fn runtime_dir() -> PathBuf {
    state_dir().parent().map(|p| p.join("runtime")).unwrap_or_else(|| state_dir().join("runtime"))
}

/// Where GeForce NOW installs its executables.
pub fn gfn_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("NVIDIA Corporation").join("GeForceNOW").join("CEF")
}
