//! English UI text translated through the Python app's ui_ko.json. User text (macro names,
//! game titles) is never passed through here.

use std::collections::HashMap;
use std::sync::OnceLock;

const KO_JSON: &str = include_str!("../../../ui_ko.json");

fn korean() -> &'static HashMap<String, String> {
    static KO: OnceLock<HashMap<String, String>> = OnceLock::new();
    KO.get_or_init(|| serde_json::from_str(KO_JSON).unwrap_or_default())
}

/// Translate `source` into `language` ("en" or "ko"). Multi-line text is translated as a
/// whole when possible, otherwise line by line, like the Python Localizer.
pub fn tr(language: &str, source: &str) -> String {
    if language != "ko" {
        return source.to_string();
    }
    let table = korean();
    if let Some(found) = table.get(source) {
        return found.clone();
    }
    if let Some(found) = composed(source) {
        return found;
    }
    source.split('\n').map(|line| table.get(line).map(String::as_str).unwrap_or(line)).collect::<Vec<_>>().join("\n")
}

/// Messages built with values in them. A match is translated through the template's own
/// ui_ko.json entry, so the app can keep the English text and still show it in Korean.
/// `{error}`, `{title}` and `{hint}` hold app text and are translated too; every other value (a
/// macro's name, a number) is kept as it is.
const COMPOSED: [&str; 20] = [
    "Action stopped: {error}",
    "Detection unavailable: {error}",
    "{name} completed. F9 now opens the list.",
    "{name}: action {step}/{total}, repeat {repeat}/{repeats}. {hint}",
    "Visual workflow could not start: {error}",
    "Workflow storage unavailable: {error}. Original file preserved.",
    "Image condition timed out: {name}",
    "Invalid workflow: {error}",
    "Invalid workflow {field}.",
    "Unknown action: {step}",
    "Unsupported step: {step}",
    "Unsupported key input: {key}",
    "Unknown key: {key}. Use names such as Ctrl+A, Enter, Space.",
    "This key is unavailable on the Windows keyboard: {code}.",
    "The GFN Flow VPN service is unavailable (Windows error {code}).",
    "\"{name}\" already uses {key} for this game.",
    "Enter a whole number for {title}.",
    "Choose or enter {title} in Settings.",
    "Captured click position {x},{y}. Save the macro to keep it.",
    "Profile '{name}' was not found.",
];

struct Pattern {
    template: &'static str,
    /// The text between the values; a quick check before the regex runs.
    literals: Vec<&'static str>,
    names: Vec<&'static str>,
    regex: fancy_regex::Regex,
}

impl Pattern {
    fn new(template: &'static str) -> Option<Self> {
        let (mut literals, mut names, mut regex) = (Vec::new(), Vec::new(), String::from("(?s)\\A"));
        let mut rest = template;
        while let Some((literal, tail)) = rest.split_once('{') {
            let (name, after) = tail.split_once('}')?;
            literals.push(literal);
            names.push(name);
            regex += &fancy_regex::escape(literal);
            regex += "(.+)";
            rest = after;
        }
        literals.push(rest);
        regex += &fancy_regex::escape(rest);
        regex += "\\z";
        Some(Pattern { template, literals, names, regex: fancy_regex::Regex::new(&regex).ok()? })
    }
}

fn composed(source: &str) -> Option<String> {
    static PATTERNS: OnceLock<Vec<Pattern>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| COMPOSED.into_iter().filter_map(Pattern::new).collect());
    patterns.iter().filter(|p| p.literals.iter().all(|l| source.contains(l))).find_map(|pattern| {
        let found = pattern.regex.captures(source).ok().flatten()?;
        let korean = korean().get(pattern.template)?;
        let mut out = String::with_capacity(korean.len() + source.len());
        // One pass, so braces inside a value are never taken for a placeholder.
        let mut rest = korean.as_str();
        while let Some((before, tail)) = rest.split_once('{') {
            let (name, after) = tail.split_once('}')?;
            let value = found.get(1 + pattern.names.iter().position(|n| *n == name)?)?.as_str();
            out += before;
            if matches!(name, "error" | "title" | "hint") { out += &tr("ko", value) } else { out += value }
            rest = after;
        }
        out += rest;
        Some(out)
    })
}

/// Whether a translation exists (for tests and for finding missing strings).
pub fn has_korean(source: &str) -> bool {
    korean().contains_key(source)
}

/// Replace `{name}` placeholders, as Python's str.format does for named fields.
pub fn format(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (name, value) in values {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_known_text() {
        assert_eq!(tr("ko", "Settings"), "설정");
        assert_eq!(tr("en", "Settings"), "Settings");
        assert_eq!(tr("ko", "Settings\nunknown"), "설정\nunknown");
        assert_eq!(format("{name} uses {key}", &[("name", "A"), ("key", "F6")]), "A uses F6");
    }

    #[test]
    fn every_composed_message_has_korean_with_the_same_values() {
        for template in COMPOSED {
            let pattern = Pattern::new(template).unwrap();
            let korean = korean().get(template).unwrap_or_else(|| panic!("no Korean for {template}"));
            for name in &pattern.names {
                assert_eq!(korean.matches(&std::format!("{{{name}}}")).count(), 1, "{template}: {name}");
            }
            assert_eq!(korean.matches('{').count(), pattern.names.len(), "{template}");
        }
    }

    #[test]
    fn composed_messages_translate_app_text_but_never_names() {
        let stopped = tr("ko", "Action stopped: Playback cancelled.");
        assert!(stopped.contains(&korean()["Playback cancelled."]) && !stopped.contains("Action"), "{stopped}");
        // "Settings" is a translated word, but here it is a macro's name.
        let done = tr("ko", "Settings completed. F9 now opens the list.");
        assert!(done.contains("Settings") && !done.contains("completed"), "{done}");
        // The controller appends an already translated hint.
        let hint = tr("ko", "F9 stops playback.");
        let progress = tr("ko", &std::format!("a: action b: action 3/19, repeat 1/100. {hint}"));
        assert!(progress.contains("a: action b") && progress.contains("3/19") && progress.ends_with(&hint), "{progress}");
        assert_eq!(tr("ko", "{name} completed. F9 now opens the list.").matches("{name}").count(), 1);
        assert_eq!(tr("en", "Action stopped: Playback cancelled."), "Action stopped: Playback cancelled.");
        assert_eq!(tr("ko", "Action stopped: something new"), tr("ko", "Action stopped: {error}").replace("{error}", "something new"));
    }
}
