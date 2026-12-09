use super::{LocalAgentRoute, local_agent_route};
use crate::settings::LocalAgentBackend::{Claude, Codex};

#[test]
fn a_prompt_with_no_live_session_starts_one() {
    for turn_running in [false, true] {
        assert_eq!(
            local_agent_route(None, Claude, turn_running),
            LocalAgentRoute::StartSession
        );
    }
}

#[test]
fn a_prompt_for_the_running_session_of_the_selected_backend_follows_up() {
    for turn_running in [false, true] {
        assert_eq!(
            local_agent_route(Some(Codex), Codex, turn_running),
            LocalAgentRoute::FollowUp
        );
    }
}

#[test]
fn a_backend_switch_starts_a_new_session_once_the_running_one_is_idle() {
    assert_eq!(
        local_agent_route(Some(Claude), Codex, false),
        LocalAgentRoute::StartSession
    );
    assert_eq!(
        local_agent_route(Some(Claude), Codex, true),
        LocalAgentRoute::FollowUp,
        "a prompt during a running turn still goes to the agent running it"
    );
}
