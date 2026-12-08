//! Legacy login profiles (profiles.ini, UTF-16) from the AutoHotkey version. Imported login
//! macros still reference them by name until edited.

use std::collections::BTreeMap;
use std::path::Path;

use crate::pattern;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub title_re: String,
    pub user: String,
    pub credential_key: String,
    pub ref_width: i64,
    pub ref_height: i64,
    pub steps: Vec<String>,
}

impl Profile {
    pub fn detection(name: &str, title_re: &str, ref_width: i64, ref_height: i64) -> Self {
        Profile {
            name: name.into(),
            title_re: title_re.into(),
            user: String::new(),
            credential_key: String::new(),
            ref_width,
            ref_height,
            steps: Vec::new(),
        }
    }

    pub fn matches(&self, title: &str) -> bool {
        !self.title_re.is_empty() && pattern::search(&self.title_re, title)
    }
}

pub fn detect_profile<'a>(profiles: &'a [Profile], title: &str) -> Option<&'a Profile> {
    profiles.iter().find(|profile| profile.matches(title))
}

/// Global settings (TypeDelay, StepDelay) and profiles, in file order.
#[derive(Debug, Clone, Default)]
pub struct LegacyProfiles {
    pub settings: BTreeMap<String, String>,
    pub profiles: Vec<Profile>,
}

impl LegacyProfiles {
    pub fn setting(&self, key: &str, default: i64) -> i64 {
        self.settings.get(key).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
    }
}

/// Decode profiles.ini bytes: UTF-16 with or without a BOM, or UTF-8 with a BOM.
pub fn decode_text(bytes: &[u8]) -> String {
    let (little, body) = match bytes {
        [0xff, 0xfe, rest @ ..] => (true, rest),
        [0xfe, 0xff, rest @ ..] => (false, rest),
        [0xef, 0xbb, 0xbf, rest @ ..] => return String::from_utf8_lossy(rest).into_owned(),
        _ => (true, bytes),
    };
    let units: Vec<u16> = body
        .as_chunks::<2>().0.iter()
        .map(|pair| if little { u16::from_le_bytes([pair[0], pair[1]]) } else { u16::from_be_bytes([pair[0], pair[1]]) })
        .collect();
    String::from_utf16_lossy(&units)
}

/// configparser with `interpolation=None, strict=False` and case-sensitive keys.
pub fn parse(text: &str) -> LegacyProfiles {
    let mut sections: Vec<(String, BTreeMap<String, String>)> = Vec::new();
    let mut current: Option<usize> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].to_string();
            current = Some(match sections.iter().position(|(n, _)| *n == name) {
                Some(index) => index,
                None => {
                    sections.push((name, BTreeMap::new()));
                    sections.len() - 1
                }
            });
            continue;
        }
        let Some(index) = current else { continue };
        let split = line.find(['=', ':']);
        let (key, value) = match split {
            Some(at) => (line[..at].trim(), line[at + 1..].trim()),
            None => (line, ""),
        };
        sections[index].1.insert(key.to_string(), value.to_string());
    }
    let mut result = LegacyProfiles::default();
    for (name, values) in sections {
        if name == "global" {
            result.settings = values;
            continue;
        }
        let get = |key: &str| values.get(key).cloned();
        result.profiles.push(Profile {
            title_re: get("TitleRe").unwrap_or_default(),
            user: get("User").unwrap_or_default(),
            credential_key: get("CredKey").unwrap_or_else(|| name.clone()),
            ref_width: get("RefWidth").and_then(|v| v.parse().ok()).unwrap_or(1920),
            ref_height: get("RefHeight").and_then(|v| v.parse().ok()).unwrap_or(1080),
            steps: get("Steps")
                .unwrap_or_default()
                .split('|')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
            name,
        });
    }
    result
}

pub fn load(path: &Path) -> LegacyProfiles {
    match std::fs::read(path) {
        Ok(bytes) => parse(&decode_text(&bytes)),
        Err(_) => LegacyProfiles::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_profiles_ini() {
        let text = "[global]\nTypeDelay=-1\nStepDelay=15\n\n[스타레일]\nTitleRe=스타\\s*레일|(?i)star\\s*rail\nUser=\nCredKey=old-password.x\nSteps=click:1,2|wait:300| id \n";
        let parsed = parse(text);
        assert_eq!(parsed.setting("TypeDelay", 20), -1);
        assert_eq!(parsed.profiles.len(), 1);
        let profile = &parsed.profiles[0];
        assert_eq!(profile.name, "스타레일");
        assert_eq!(profile.steps, vec!["click:1,2", "wait:300", "id"]);
        assert_eq!(profile.ref_width, 1920);
        assert!(profile.matches("Honkai: Star Rail"));
    }

    #[test]
    fn decodes_utf16_with_bom() {
        let mut bytes = vec![0xff, 0xfe];
        for unit in "[a]\nTitleRe=x\n".encode_utf16() {
            bytes.extend(unit.to_le_bytes());
        }
        assert_eq!(parse(&decode_text(&bytes)).profiles[0].title_re, "x");
    }
}
