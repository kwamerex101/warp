use std::time::Duration;

use serde_json::json;

use super::{Key, Step, parse_steps};
use crate::wda::Direction;

fn parse_one(step: serde_json::Value) -> Step {
    parse_steps(&[step]).unwrap().remove(0)
}

#[test]
fn parses_every_action() {
    let steps = parse_steps(&[
        json!({"open_url": "https://example.com"}),
        json!({"launch": "com.apple.Preferences"}),
        json!({"terminate": "com.apple.Preferences"}),
        json!({"tap": "Log in", "confirm": true}),
        json!({"type": "hello"}),
        json!({"key": "return"}),
        json!({"key": "delete"}),
        json!({"home": true}),
        json!({"back": true}),
        json!({"swipe": "up"}),
        json!({"swipe": "down"}),
        json!({"swipe": "left"}),
        json!({"swipe": "right"}),
        json!({"wait_for": "Welcome", "timeout_s": 3}),
        json!({"screenshot": true}),
    ])
    .unwrap();
    assert_eq!(
        steps,
        vec![
            Step::OpenUrl("https://example.com".into()),
            Step::Launch("com.apple.Preferences".into()),
            Step::Terminate("com.apple.Preferences".into()),
            Step::Tap {
                target: "Log in".into(),
                confirm: true
            },
            Step::Type("hello".into()),
            Step::Key(Key::Return),
            Step::Key(Key::Delete),
            Step::Home,
            Step::Back,
            Step::Swipe(Direction::Up),
            Step::Swipe(Direction::Down),
            Step::Swipe(Direction::Left),
            Step::Swipe(Direction::Right),
            Step::WaitFor {
                text: "Welcome".into(),
                timeout: Duration::from_secs(3)
            },
            Step::Screenshot,
        ]
    );
}

#[test]
fn tap_confirm_defaults_false() {
    assert_eq!(
        parse_one(json!({"tap": "Log in"})),
        Step::Tap {
            target: "Log in".into(),
            confirm: false
        }
    );
}

#[test]
fn wait_for_timeout_defaults_to_10s() {
    assert_eq!(
        parse_one(json!({"wait_for": "Welcome"})),
        Step::WaitFor {
            text: "Welcome".into(),
            timeout: Duration::from_secs(10)
        }
    );
}

#[test]
fn rejects_unknown_action_naming_index() {
    let err = parse_steps(&[json!({"tap": "A"}), json!({"open": "Settings"})]).unwrap_err();
    assert_eq!(err, "step 2: unknown action \"open\"");
}

#[test]
fn rejects_non_object_step() {
    let err = parse_steps(&[json!("tap")]).unwrap_err();
    assert_eq!(err, "step 1: expected an object");
}

#[test]
fn rejects_wrong_value_type() {
    assert_eq!(
        parse_steps(&[json!({"home": true}), json!({"tap": 5})]).unwrap_err(),
        "step 2: \"tap\" needs a string"
    );
    assert_eq!(
        parse_steps(&[json!({"tap": "A", "confirm": "yes"})]).unwrap_err(),
        "step 1: \"confirm\" needs a boolean"
    );
    assert_eq!(
        parse_steps(&[json!({"wait_for": "A", "timeout_s": "soon"})]).unwrap_err(),
        "step 1: \"timeout_s\" needs a positive number"
    );
    assert_eq!(
        parse_steps(&[json!({"key": "escape"})]).unwrap_err(),
        "step 1: \"key\" must be \"return\" or \"delete\""
    );
    assert_eq!(
        parse_steps(&[json!({"swipe": "sideways"})]).unwrap_err(),
        "step 1: \"swipe\" must be \"up\", \"down\", \"left\" or \"right\""
    );
    assert_eq!(
        parse_steps(&[json!({"home": "yes"})]).unwrap_err(),
        "step 1: \"home\" needs true"
    );
}

#[test]
fn rejects_two_actions_in_one_step() {
    let err = parse_steps(&[json!({"home": true, "back": true})]).unwrap_err();
    assert_eq!(err, "step 1: expected one action, found 2");
}

#[test]
fn rejects_modifier_without_its_action() {
    assert_eq!(
        parse_steps(&[json!({"confirm": true})]).unwrap_err(),
        "step 1: expected one action, found 0"
    );
    assert_eq!(
        parse_steps(&[json!({"home": true, "confirm": true})]).unwrap_err(),
        "step 1: \"confirm\" only applies to \"tap\""
    );
    assert_eq!(
        parse_steps(&[json!({"home": true, "timeout_s": 5})]).unwrap_err(),
        "step 1: \"timeout_s\" only applies to \"wait_for\""
    );
}

#[test]
fn rejects_empty_list() {
    assert_eq!(parse_steps(&[]).unwrap_err(), "steps must not be empty");
    assert_eq!(
        parse_steps(&[json!({})]).unwrap_err(),
        "step 1: expected one action, found 0"
    );
}
