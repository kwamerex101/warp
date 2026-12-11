use super::*;

/// The shape of Codex's `models_cache.json`, trimmed to the fields that matter.
const CODEX_MODELS_CACHE: &str = r#"{
    "fetched_at": "2026-12-10T00:00:00Z",
    "models": [
        {
            "slug": "gpt-6-luna",
            "display_name": "GPT-6-Luna",
            "description": "Fast and affordable model for easier tasks.",
            "visibility": "list",
            "priority": 8,
            "supported_reasoning_levels": [
                {"effort": "low", "description": "Fast"},
                {"effort": "medium", "description": "Balanced"}
            ],
            "model_messages": {"persistent_instructions": "ignored"}
        },
        {
            "slug": "codex-auto-review",
            "display_name": "Codex Auto Review",
            "description": "Automatic approval review model for Codex.",
            "visibility": "hide",
            "priority": 12,
            "supported_reasoning_levels": [{"effort": "low"}]
        },
        {
            "slug": "gpt-6.2-sol",
            "display_name": "GPT-6.2-Sol",
            "description": "Fast, go-to model for coding and everyday work.",
            "visibility": "list",
            "priority": 1,
            "supported_reasoning_levels": [
                {"effort": "low"}, {"effort": "xhigh"}, {"effort": "ultra"}
            ]
        }
    ]
}"#;

fn efforts(values: &[&str]) -> Vec<EffortOption> {
    values
        .iter()
        .map(|value| EffortOption::from_value(value))
        .collect()
}

#[test]
fn codex_cache_lists_visible_models_by_priority() {
    let catalog = parse_codex_models_cache(CODEX_MODELS_CACHE, None).unwrap();
    let slugs: Vec<&str> = catalog
        .models
        .iter()
        .map(|model| model.value.as_str())
        .collect();
    assert_eq!(slugs, ["gpt-6.2-sol", "gpt-6-luna"]);
    let luna = catalog.model("gpt-6-luna").unwrap();
    assert_eq!(luna.label, "GPT-6-Luna");
    assert_eq!(
        luna.description,
        "Fast and affordable model for easier tasks"
    );
    assert_eq!(luna.efforts, efforts(&["low", "medium"]));
    assert_eq!(
        catalog.model("gpt-6.2-sol").unwrap().efforts[1],
        EffortOption {
            value: "xhigh".to_owned(),
            label: "Extra high".to_owned(),
        }
    );
}

#[test]
fn codex_default_efforts_follow_the_configured_model() {
    let configured = parse_codex_models_cache(CODEX_MODELS_CACHE, Some("gpt-6-luna")).unwrap();
    assert_eq!(configured.default_efforts, efforts(&["low", "medium"]));
    let first_listed = parse_codex_models_cache(CODEX_MODELS_CACHE, Some("retired")).unwrap();
    assert_eq!(
        first_listed.default_efforts,
        efforts(&["low", "xhigh", "ultra"])
    );
}

#[test]
fn codex_cache_rejects_other_shapes() {
    assert!(parse_codex_models_cache("[]", None).is_err());
    assert!(parse_codex_models_cache("not json", None).is_err());
}

#[test]
fn codex_default_model_comes_from_config_toml() {
    assert_eq!(
        parse_codex_default_model("model = \"gpt-6.2-sol\"\nmodel_reasoning_effort = \"low\"\n")
            .as_deref(),
        Some("gpt-6.2-sol")
    );
    assert_eq!(parse_codex_default_model("[profiles]\n"), None);
    assert_eq!(parse_codex_default_model("not = = toml"), None);
}

#[test]
fn missing_codex_home_gives_an_empty_catalog() {
    let catalog = load_codex_catalog_from(Path::new("/nonexistent/codex-home"));
    assert_eq!(catalog, ModelCatalog::default());
}

#[test]
fn efforts_depend_on_the_model() {
    let catalog = claude_fallback_catalog();
    assert!(catalog.is_effort_valid("opus", "xhigh"));
    assert!(!catalog.is_effort_valid("claude-opus-4-6", "xhigh"));
    assert!(catalog.is_effort_valid("claude-opus-4-6", "max"));
    assert!(catalog.efforts_for("claude-haiku-4-5-20251001").is_empty());
    // The agent's default model, and a model it no longer offers, take the default's efforts.
    assert_eq!(catalog.efforts_for(""), catalog.default_efforts.as_slice());
    assert_eq!(
        catalog.efforts_for("retired"),
        catalog.default_efforts.as_slice()
    );
}

#[test]
fn claude_fallback_leaves_out_the_adapter_default() {
    let catalog = claude_fallback_catalog();
    assert!(catalog.model("default").is_none());
    assert_eq!(catalog.models[0].value, "opus");
    assert!(
        catalog
            .default_efforts
            .iter()
            .all(|effort| effort.value != "default")
    );
}

#[test]
fn resolve_keeps_offered_values() {
    let catalog = claude_fallback_catalog();
    assert_eq!(
        catalog.resolve("sonnet", "high"),
        ModelSelection {
            model: Some("sonnet".to_owned()),
            effort: Some("high".to_owned()),
        }
    );
    assert_eq!(catalog.resolve("", ""), ModelSelection::default());
    assert_eq!(
        catalog.resolve("", "max"),
        ModelSelection {
            model: None,
            effort: Some("max".to_owned()),
        }
    );
}

#[test]
fn resolve_falls_back_to_the_default_for_values_no_longer_offered() {
    let catalog = claude_fallback_catalog();
    assert_eq!(
        catalog.resolve("retired-model", "high"),
        ModelSelection {
            model: None,
            effort: Some("high".to_owned()),
        }
    );
    assert_eq!(
        catalog.resolve("claude-opus-4-6", "xhigh"),
        ModelSelection {
            model: Some("claude-opus-4-6".to_owned()),
            effort: None,
        }
    );
}

#[test]
fn model_and_effort_settings_default_to_the_agent_default() {
    use settings::Setting as _;

    use crate::settings::{LocalClaudeEffort, LocalClaudeModel, LocalCodexEffort, LocalCodexModel};

    assert_eq!(LocalClaudeModel::default_value(), "");
    assert_eq!(LocalClaudeEffort::default_value(), "");
    assert_eq!(LocalCodexModel::default_value(), "");
    assert_eq!(LocalCodexEffort::default_value(), "");
    assert_eq!(
        LocalClaudeModel::toml_path(),
        Some("agents.third_party.local_claude_model")
    );
    assert_eq!(
        LocalCodexEffort::toml_path(),
        Some("agents.third_party.local_codex_effort")
    );
}
