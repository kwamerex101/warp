use std::time::Duration;

use serde_json::{Map, Value};

pub(crate) use crate::wda::Direction;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    OpenUrl(String),
    Launch(String),
    Terminate(String),
    Tap { target: String, confirm: bool },
    Type(String),
    Key { key: Key, confirm: bool },
    Home,
    Back,
    Swipe(Direction),
    WaitFor { text: String, timeout: Duration },
    Screenshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Return,
    Delete,
}

/// Modifier keys that qualify an action rather than being one.
const MODIFIERS: [&str; 2] = ["confirm", "timeout_s"];
const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Parses the wire form of a step list. Indexes in error messages are 1-based.
pub(crate) fn parse_steps(steps: &[Value]) -> Result<Vec<Step>, String> {
    if steps.is_empty() {
        return Err("steps must not be empty".to_owned());
    }
    steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            parse_step(step).map_err(|message| format!("step {}: {message}", index + 1))
        })
        .collect()
}

fn parse_step(step: &Value) -> Result<Step, String> {
    let object = step.as_object().ok_or("expected an object")?;
    let mut actions = object
        .iter()
        .filter(|(key, _)| !MODIFIERS.contains(&key.as_str()));
    let (Some((action, value)), None) = (actions.next(), actions.next()) else {
        let found = object
            .keys()
            .filter(|key| !MODIFIERS.contains(&key.as_str()))
            .count();
        return Err(format!("expected one action, found {found}"));
    };

    let parsed = match action.as_str() {
        "open_url" => Step::OpenUrl(non_empty(action, value)?),
        "launch" => Step::Launch(non_empty(action, value)?),
        "terminate" => Step::Terminate(non_empty(action, value)?),
        "tap" => Step::Tap {
            target: non_empty(action, value)?,
            confirm: confirm(object)?,
        },
        "type" => Step::Type(non_empty(action, value)?),
        "key" => {
            let key = match string(action, value)?.as_str() {
                "return" => Key::Return,
                "delete" => Key::Delete,
                _ => return Err("\"key\" must be \"return\" or \"delete\"".to_owned()),
            };
            Step::Key {
                key,
                confirm: confirm(object)?,
            }
        }
        "home" => flag(action, value, Step::Home)?,
        "back" => flag(action, value, Step::Back)?,
        "swipe" => match string(action, value)?.as_str() {
            "up" => Step::Swipe(Direction::Up),
            "down" => Step::Swipe(Direction::Down),
            "left" => Step::Swipe(Direction::Left),
            "right" => Step::Swipe(Direction::Right),
            _ => {
                return Err("\"swipe\" must be \"up\", \"down\", \"left\" or \"right\"".to_owned());
            }
        },
        "wait_for" => {
            let timeout = match object.get("timeout_s") {
                None => DEFAULT_WAIT_TIMEOUT,
                Some(seconds) => seconds
                    .as_f64()
                    .filter(|seconds| *seconds > 0.0)
                    .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                    .ok_or("\"timeout_s\" needs a positive number")?,
            };
            Step::WaitFor {
                text: non_empty(action, value)?,
                timeout,
            }
        }
        "screenshot" => flag(action, value, Step::Screenshot)?,
        _ => return Err(format!("unknown action \"{action}\"")),
    };

    if !matches!(action.as_str(), "tap" | "key") && object.contains_key("confirm") {
        return Err("\"confirm\" only applies to \"tap\" and \"key\"".to_owned());
    }
    if action != "wait_for" && object.contains_key("timeout_s") {
        return Err("\"timeout_s\" only applies to \"wait_for\"".to_owned());
    }
    Ok(parsed)
}

fn confirm(object: &Map<String, Value>) -> Result<bool, String> {
    match object.get("confirm") {
        None => Ok(false),
        Some(confirm) => confirm
            .as_bool()
            .ok_or_else(|| "\"confirm\" needs a boolean".to_owned()),
    }
}

fn string(action: &str, value: &Value) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("\"{action}\" needs a string"))
}

/// A string that must hold more than whitespace, since acting on nothing is always a mistake.
fn non_empty(action: &str, value: &Value) -> Result<String, String> {
    let text = string(action, value)?;
    if text.trim().is_empty() {
        return Err(format!("\"{action}\" needs a non-empty string"));
    }
    Ok(text)
}

fn flag(action: &str, value: &Value, step: Step) -> Result<Step, String> {
    match value.as_bool() {
        Some(true) => Ok(step),
        Some(false) | None => Err(format!("\"{action}\" needs true")),
    }
}

#[cfg(test)]
#[path = "steps_tests.rs"]
mod tests;
