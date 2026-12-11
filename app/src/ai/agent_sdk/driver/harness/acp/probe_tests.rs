use serde_json::json;

use super::*;

/// The `configOptions` `claude-agent-acp` 0.117.0 returns from `session/new`, trimmed.
fn claude_config_options() -> Value {
    json!([
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "default",
            "options": [
                {"value": "default", "name": "Default (recommended)", "description": "Opus 5.5"},
                {"value": "opus", "name": "Opus 5.5", "description": "Best for everyday, complex tasks"},
                {"group": "Older", "options": [
                    {"value": "claude-sonnet-4-6", "name": "Sonnet 4.6", "description": "Efficient for routine tasks"}
                ]}
            ]
        },
        {
            "id": "effort",
            "name": "Effort",
            "category": "thought_level",
            "type": "select",
            "currentValue": "medium",
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "low", "name": "Low"},
                {"value": "xhigh", "name": "Xhigh"}
            ]
        },
        {
            "id": "fast",
            "category": "speed",
            "type": "select",
            "options": [{"value": "off", "name": "Off"}]
        }
    ])
}

#[test]
fn advertised_choices_reads_a_category_with_grouped_choices() {
    let (id, choices) = advertised_choices(&claude_config_options(), "model").unwrap();
    assert_eq!(id, "model");
    let values: Vec<&str> = choices.iter().map(|choice| choice.value.as_str()).collect();
    assert_eq!(values, ["default", "opus", "claude-sonnet-4-6"]);
    assert_eq!(
        choices[1],
        AdvertisedChoice {
            value: "opus".to_owned(),
            name: "Opus 5.5".to_owned(),
            description: "Best for everyday, complex tasks".to_owned(),
        }
    );
}

#[test]
fn advertised_choices_is_none_without_the_category() {
    assert!(advertised_choices(&claude_config_options(), "mode").is_none());
    assert!(advertised_choices(&Value::Null, "model").is_none());
}

#[test]
fn efforts_leave_out_the_adapter_default() {
    assert_eq!(
        efforts(&claude_config_options()),
        [
            EffortOption {
                value: "low".to_owned(),
                label: "Low".to_owned(),
            },
            EffortOption {
                value: "xhigh".to_owned(),
                label: "Xhigh".to_owned(),
            }
        ]
    );
    assert!(efforts(&json!([])).is_empty());
}
