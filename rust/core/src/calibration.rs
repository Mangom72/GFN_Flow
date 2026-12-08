//! Login calibration for legacy profiles: re-record a profile's click positions in the live
//! game window, one Ctrl+Alt+Space per point, then rewrite its profiles.ini section. The state
//! file and its format are shared with the Python app.

use std::path::Path;

use fancy_regex::{NoExpand, Regex};
use serde_json::{Value, json};

use crate::detection::Window;
use crate::profiles::{Profile, detect_profile};
use crate::{Error, Result};

pub fn labels(profile: &str) -> &'static [&'static str] {
    match profile {
        "스타레일" => &["아이디 입력칸", "비밀번호 입력칸", "로그인 / 게임 시작 버튼"],
        "젠존제" => &["이메일 입력칸", "비밀번호 입력칸", "로그인 / 게임 시작 버튼"],
        "명조" => &["이메일 입력칸", "비밀번호 입력칸", "로그인 버튼", "약관 전체 동의", "수락 / 게임 시작 버튼"],
        "이환" => &["이메일 로그인 선택", "비밀번호 입력칸 / 다음 버튼", "로그인 / 게임 시작 버튼"],
        _ => &[],
    }
}

fn click_point(step: &str) -> Option<(i64, i64)> {
    let (x, y) = step.strip_prefix("click:")?.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// The profile's distinct click positions, in order.
pub fn points(profile: &Profile) -> Vec<(i64, i64)> {
    let mut points = Vec::new();
    for point in profile.steps.iter().filter_map(|s| click_point(s)) {
        if !points.contains(&point) {
            points.push(point);
        }
    }
    points
}

fn write_state(path: &Path, state: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("calibration.json");
    let temporary = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&temporary, serde_json::to_string(state)?)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

fn read_state(path: &Path) -> Result<Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .ok_or_else(|| Error::msg("진행 중인 좌표 보정이 없습니다. 먼저 Ctrl+Alt+M을 누르세요"))
}

fn point_list(value: &Value) -> Vec<(i64, i64)> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|p| Some((p.get(0)?.as_i64()?, p.get(1)?.as_i64()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// Start calibrating the profile detected for `window`.
pub fn start(profiles: &[Profile], window: &Window, state_path: &Path) -> Result<()> {
    let Some(profile) = detect_profile(profiles, &window.title) else {
        return Err(Error::msg("보정할 게임의 로그인 화면을 활성화한 뒤 Ctrl+Alt+M을 누르세요"));
    };
    if window.width < 640 || window.height < 360 {
        return Err(Error::msg("GFN 창 크기를 확인할 수 없어 보정을 중단했습니다"));
    }
    let old_points = points(profile);
    if old_points.is_empty() {
        return Err(Error::msg("This login profile has no click positions to calibrate."));
    }
    let state = json!({
        "profile": profile.name,
        "window": {
            "address": window.address,
            "title": window.title,
            "class": window.window_class,
            "x": window.x,
            "y": window.y,
            "width": window.width,
            "height": window.height,
        },
        "old_points": old_points.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
        "new_points": [],
    });
    write_state(state_path, &state)
}

/// The calibration in progress: window address, step (1-based), total and the point's label.
pub fn progress(state_path: &Path) -> Option<(String, usize, usize, Option<&'static str>)> {
    let state = read_state(state_path).ok()?;
    let index = point_list(&state["new_points"]).len();
    let total = point_list(&state["old_points"]).len();
    let address = state["window"]["address"].as_str()?.to_string();
    if index >= total {
        return None;
    }
    let profile = state["profile"].as_str().unwrap_or_default();
    Some((address, index + 1, total, labels(profile).get(index).copied()))
}

/// Record the pointer as the next point. Returns true once every point is saved.
pub fn capture(profiles: &[Profile], state_path: &Path, config_path: &Path, current: &Window, cursor: (i32, i32)) -> Result<bool> {
    let mut state = read_state(state_path)?;
    let profile_name = state["profile"].as_str().unwrap_or_default().to_string();
    let Some(profile) = profiles.iter().find(|p| p.name == profile_name) else {
        return Err(Error::msg(format!("'{profile_name}' 프로필을 찾을 수 없습니다")));
    };
    let saved = state["window"].clone();
    if current.address != saved["address"].as_str().unwrap_or_default() {
        return Err(Error::msg("보정을 시작한 GFN 창을 활성화한 상태에서 좌표를 기록하세요"));
    }
    let size = |key: &str| saved[key].as_i64().unwrap_or(0);
    if (i64::from(current.width), i64::from(current.height)) != (size("width"), size("height")) {
        return Err(Error::msg("보정 중 GFN 창 크기가 바뀌었습니다. Ctrl+Alt+M으로 다시 시작하세요"));
    }
    let local = (i64::from(cursor.0 - current.x), i64::from(cursor.1 - current.y));
    if !(0..i64::from(current.width)).contains(&local.0) || !(0..i64::from(current.height)).contains(&local.1) {
        return Err(Error::msg("마우스를 GFN 창 안의 지정할 위치에 올려놓으세요"));
    }
    let old_points = point_list(&state["old_points"]);
    let mut new_points = point_list(&state["new_points"]);
    if new_points.len() >= old_points.len() {
        return Err(Error::msg("좌표 보정이 이미 완료됐습니다"));
    }
    new_points.push(local);
    state["new_points"] = json!(new_points.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>());
    if new_points.len() < old_points.len() {
        write_state(state_path, &state)?;
        return Ok(false);
    }
    save(profile, (size("width"), size("height")), &old_points, &new_points, config_path)?;
    let _ = std::fs::remove_file(state_path);
    Ok(true)
}

/// Stop a calibration; false if none was running. The profile is unchanged.
pub fn cancel(state_path: &Path) -> bool {
    let existed = state_path.exists();
    let _ = std::fs::remove_file(state_path);
    existed
}

fn encode_utf16(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    for unit in text.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// Rewrite the profile's section: the window size becomes the reference and each click moves
/// to its calibrated point. A backup of the old file is kept as profiles.ini.bak.
fn save(profile: &Profile, size: (i64, i64), old: &[(i64, i64)], new: &[(i64, i64)], config_path: &Path) -> Result<()> {
    let mut steps = Vec::new();
    for step in &profile.steps {
        match click_point(step) {
            Some(point) => {
                let index = old.iter().position(|p| *p == point).ok_or_else(|| Error::msg("Calibration points changed."))?;
                let (x, y) = new[index];
                steps.push(format!("click:{x},{y}"));
            }
            None => steps.push(step.clone()),
        }
    }
    let bytes = std::fs::read(config_path)?;
    let source = crate::profiles::decode_text(&bytes).replace("\r\n", "\n");
    let section = Regex::new(&format!(r"(?ms)(^\[{}\]\s*$)(.*?)(?=^\[|\z)", fancy_regex::escape(&profile.name)))
        .map_err(|e| Error::msg(e.to_string()))?;
    let Some(found) = section.captures(&source).map_err(|e| Error::msg(e.to_string()))? else {
        return Err(Error::msg(format!("'{}' 프로필 설정 구역을 찾지 못했습니다", profile.name)));
    };
    let body = found.get(2).ok_or_else(|| Error::msg("profile section"))?;
    let mut block = body.as_str().to_string();
    for (key, value) in [("RefWidth", size.0.to_string()), ("RefHeight", size.1.to_string()), ("Steps", steps.join("|"))] {
        let line = Regex::new(&format!(r"(?m)^{key}=.*$")).map_err(|e| Error::msg(e.to_string()))?;
        block = line.replacen(&block, 1, NoExpand(&format!("{key}={value}"))).into_owned();
    }
    let updated = format!("{}{block}{}", &source[..body.start()], &source[body.end()..]);
    let backup = config_path.with_extension("ini.bak");
    std::fs::copy(config_path, backup)?;
    let name = config_path.file_name().and_then(|n| n.to_str()).unwrap_or("profiles.ini");
    let temporary = config_path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&temporary, encode_utf16(&updated))?;
    std::fs::rename(&temporary, config_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> Window {
        Window {
            address: "a1.2".into(),
            title: "Zenless Zone Zero".into(),
            window_class: "geforcenow".into(),
            x: 100,
            y: 50,
            width: 1280,
            height: 720,
        }
    }

    #[test]
    fn calibrates_and_rewrites_the_section() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("profiles.ini");
        let state = dir.path().join("calibration.json");
        let ini = "[Settings]\nTypeDelay=20\n[젠존제]\nTitleRe=Zenless\nRefWidth=1920\nRefHeight=1080\nSteps=click:10,20|id|click:30,40|click:10,20\n[Other]\nSteps=click:1,1\n";
        std::fs::write(&config, encode_utf16(ini)).unwrap();
        let profiles = crate::profiles::load(&config).profiles;
        start(&profiles, &window(), &state).unwrap();
        assert_eq!(progress(&state), Some(("a1.2".into(), 1, 2, Some("이메일 입력칸"))));
        assert!(!capture(&profiles, &state, &config, &window(), (110, 70)).unwrap());
        assert_eq!(progress(&state).unwrap().1, 2);
        assert!(capture(&profiles, &state, &config, &window(), (5, 5)).is_err()); // Outside the window.
        assert!(capture(&profiles, &state, &config, &window(), (400, 300)).unwrap());
        assert!(!state.exists());
        let saved = crate::profiles::load(&config);
        let profile = saved.profiles.iter().find(|p| p.name == "젠존제").unwrap();
        assert_eq!(profile.steps, ["click:10,20", "id", "click:300,250", "click:10,20"]);
        assert_eq!((profile.ref_width, profile.ref_height), (1280, 720));
        assert_eq!(saved.profiles.iter().find(|p| p.name == "Other").unwrap().steps, ["click:1,1"]);
        assert!(dir.path().join("profiles.ini.bak").exists());
        assert!(std::fs::read(&config).unwrap().starts_with(&[0xff, 0xfe]));
    }

    #[test]
    fn cancel_reports_whether_one_ran() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("calibration.json");
        assert!(!cancel(&state));
        std::fs::write(&state, "{}").unwrap();
        assert!(cancel(&state));
    }
}
