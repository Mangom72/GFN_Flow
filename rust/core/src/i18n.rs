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
    source.split('\n').map(|line| table.get(line).map(String::as_str).unwrap_or(line)).collect::<Vec<_>>().join("\n")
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
}
