use super::*;
use crate::ai::local_agent_models::claude_fallback_catalog;

fn values(choices: &[LocalModelChoice]) -> Vec<&str> {
    choices.iter().map(|choice| choice.value.as_str()).collect()
}

#[test]
fn model_choices_start_with_the_default() {
    let catalog = claude_fallback_catalog();
    let choices = local_model_choices(&catalog, "");
    assert_eq!(choices[0], LocalModelChoice::agent_default());
    assert_eq!(choices.len(), catalog.models.len() + 1);
    assert_eq!(choices[1].label, "Opus 5.5");
    assert_eq!(selected_choice(&choices, ""), 0);
    assert_eq!(selected_choice(&choices, "opus"), 1);
}

#[test]
fn a_saved_model_no_longer_offered_shows_as_unavailable() {
    let catalog = claude_fallback_catalog();
    let choices = local_model_choices(&catalog, "claude-retired");
    let last = choices.last().unwrap();
    assert_eq!(last.label, UNAVAILABLE_CHOICE_LABEL);
    assert_eq!(last.description, "claude-retired");
    assert_eq!(
        selected_choice(&choices, "claude-retired"),
        choices.len() - 1
    );
}

#[test]
fn effort_choices_follow_the_model() {
    let catalog = claude_fallback_catalog();
    assert_eq!(
        values(&local_effort_choices(&catalog, "claude-opus-4-6", "")),
        ["", "low", "medium", "high", "max"]
    );
    assert_eq!(
        values(&local_effort_choices(
            &catalog,
            "claude-haiku-4-5-20251001",
            ""
        )),
        [""]
    );
    let choices = local_effort_choices(&catalog, "claude-opus-4-6", "xhigh");
    assert_eq!(choices.last().unwrap().label, UNAVAILABLE_CHOICE_LABEL);
}
