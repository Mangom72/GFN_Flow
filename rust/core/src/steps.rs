//! Macro actions. Stored as strings ("wait:500", "click:10,20", "key:Ctrl+A"), exactly as the
//! Python app stores them; parsed here for validation and playback.

use crate::keys::key_codes;
use crate::{Error, Result};

pub const BUTTONS: [&str; 8] = ["Left", "Right", "Middle", "Side", "Extra", "Forward", "Back", "Task"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Types the saved account ID.
    Id,
    /// Types the saved password.
    Pw,
    /// Ctrl+A, Backspace.
    Clear,
    Tab,
    Enter,
    ShiftTab,
    Wait(u32),
    Click(i64, i64),
    Move(i64, i64),
    Key(Vec<u16>),
    Down(u16),
    Up(u16),
    /// Button index into [`BUTTONS`], pressed?
    Button(u8, bool),
    Wheel(i32, i32),
    Text(String),
}

impl Action {
    /// The action's name as in the stored string ("wait", "click", "id"...).
    pub fn kind(&self) -> &'static str {
        match self {
            Action::Id => "id",
            Action::Pw => "pw",
            Action::Clear => "clear",
            Action::Tab => "tab",
            Action::Enter => "enter",
            Action::ShiftTab => "shifttab",
            Action::Wait(_) => "wait",
            Action::Click(..) => "click",
            Action::Move(..) => "move",
            Action::Key(_) => "key",
            Action::Down(_) => "down",
            Action::Up(_) => "up",
            Action::Button(..) => "button",
            Action::Wheel(..) => "wheel",
            Action::Text(_) => "text",
        }
    }
}

/// Python's int(): surrounding whitespace and a sign are allowed.
fn int(value: &str) -> Result<i64> {
    let trimmed = value.trim();
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit() || c == '_') {
        return Err(Error::msg(format!("invalid literal for int() with base 10: '{value}'")));
    }
    trimmed.replace('_', "").parse().map_err(|_| Error::msg(format!("invalid literal for int() with base 10: '{value}'")))
}

fn pair(value: &str) -> Result<(i64, i64)> {
    let parts: Vec<&str> = value.split(',').collect();
    if parts.len() != 2 {
        return Err(Error::msg(format!(
            "{} values to unpack (expected 2)",
            if parts.len() < 2 { "not enough" } else { "too many" }
        )));
    }
    Ok((int(parts[0])?, int(parts[1])?))
}

pub fn parse_step(step: &str) -> Result<Action> {
    if step.is_empty() {
        return Err(Error::msg("Every action must have a value."));
    }
    match step {
        "id" => return Ok(Action::Id),
        "pw" => return Ok(Action::Pw),
        "clear" => return Ok(Action::Clear),
        "tab" => return Ok(Action::Tab),
        "enter" => return Ok(Action::Enter),
        "shifttab" => return Ok(Action::ShiftTab),
        _ => {}
    }
    let Some((action, value)) = step.split_once(':') else {
        return Err(Error::msg(format!("Unknown action: {step}")));
    };
    match action {
        "wait" => {
            let milliseconds = int(value)?;
            if !(0..=600_000).contains(&milliseconds) {
                return Err(Error::msg("Wait must be between 0 and 600000 milliseconds."));
            }
            Ok(Action::Wait(milliseconds as u32))
        }
        "click" | "move" => {
            let (x, y) = pair(value)?;
            if x < 0 || y < 0 {
                return Err(Error::msg("Click coordinates must be nonnegative."));
            }
            Ok(if action == "click" { Action::Click(x, y) } else { Action::Move(x, y) })
        }
        "key" => Ok(Action::Key(key_codes(value)?)),
        "down" | "up" => {
            let codes = key_codes(value)?;
            if codes.len() != 1 {
                return Err(Error::msg("Press or release one key at a time."));
            }
            Ok(if action == "down" { Action::Down(codes[0]) } else { Action::Up(codes[0]) })
        }
        "button" => {
            let parts: Vec<&str> = value.split(',').collect();
            let index = (parts.len() == 2).then(|| BUTTONS.iter().position(|b| *b == parts[0])).flatten();
            match (index, parts.get(1)) {
                (Some(index), Some(&state)) if state == "0" || state == "1" => {
                    Ok(Action::Button(index as u8, state == "1"))
                }
                _ if parts.len() != 2 => Err(Error::msg(format!(
                    "{} values to unpack (expected 2)",
                    if parts.len() < 2 { "not enough" } else { "too many" }
                ))),
                _ => Err(Error::msg("Choose a mouse button and press or release.")),
            }
        }
        "wheel" => {
            let (x, y) = pair(value)?;
            if !(-120..=120).contains(&x) || !(-120..=120).contains(&y) || (x, y) == (0, 0) {
                return Err(Error::msg("Scroll must use -120 to 120 ticks and a nonzero axis."));
            }
            Ok(Action::Wheel(x as i32, y as i32))
        }
        "text" => {
            if value.chars().count() > 10_000 {
                return Err(Error::msg("Text actions are limited to 10000 characters."));
            }
            Ok(Action::Text(value.to_string()))
        }
        _ => Err(Error::msg(format!("Unknown action: {action}"))),
    }
}

/// The stored string for an action. Key chords are written with names ("Ctrl+A").
pub fn format_step(action: &Action) -> String {
    use crate::keys::key_name;
    let chord = |codes: &[u16]| codes.iter().map(|c| key_name(*c)).collect::<Vec<_>>().join("+");
    match action {
        Action::Id | Action::Pw | Action::Clear | Action::Tab | Action::Enter | Action::ShiftTab => {
            action.kind().to_string()
        }
        Action::Wait(ms) => format!("wait:{ms}"),
        Action::Click(x, y) => format!("click:{x},{y}"),
        Action::Move(x, y) => format!("move:{x},{y}"),
        Action::Key(codes) => format!("key:{}", chord(codes)),
        Action::Down(code) => format!("down:{}", chord(&[*code])),
        Action::Up(code) => format!("up:{}", chord(&[*code])),
        Action::Button(index, pressed) => format!("button:{},{}", BUTTONS[*index as usize], *pressed as u8),
        Action::Wheel(x, y) => format!("wheel:{x},{y}"),
        Action::Text(text) => format!("text:{text}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_action() {
        assert_eq!(parse_step("id").unwrap(), Action::Id);
        assert_eq!(parse_step("wait:500").unwrap(), Action::Wait(500));
        assert_eq!(parse_step("click:10,20").unwrap(), Action::Click(10, 20));
        assert_eq!(parse_step("move: 3, 4").unwrap(), Action::Move(3, 4));
        assert_eq!(parse_step("key:Ctrl+A").unwrap(), Action::Key(vec![29, 30]));
        assert_eq!(parse_step("down:LEFTSHIFT").unwrap(), Action::Down(42));
        assert_eq!(parse_step("button:Right,1").unwrap(), Action::Button(1, true));
        assert_eq!(parse_step("wheel:0,-1").unwrap(), Action::Wheel(0, -1));
        assert_eq!(parse_step("text:a:b").unwrap(), Action::Text("a:b".into()));
    }

    #[test]
    fn rejects_bad_values() {
        assert!(parse_step("").is_err());
        assert!(parse_step("wait:600001").is_err());
        assert!(parse_step("click:-1,0").is_err());
        assert!(parse_step("down:Ctrl+A").is_err());
        assert!(parse_step("button:Left,2").is_err());
        assert!(parse_step("wheel:0,0").is_err());
        assert!(parse_step("hop:1").is_err());
        assert!(parse_step("tabx").is_err());
    }

    #[test]
    fn round_trips() {
        for step in ["wait:5", "click:1,2", "key:Ctrl+A", "down:Shift", "button:Left,0", "wheel:1,0", "text:hi"] {
            let action = parse_step(step).unwrap();
            assert_eq!(parse_step(&format_step(&action)).unwrap(), action);
        }
    }
}
