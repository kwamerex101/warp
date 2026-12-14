use std::path::Path;

use super::*;

#[test]
fn exit_commands() {
    assert_eq!(exit_command(HandoffAgent::Claude), Some("/exit"));
    assert_eq!(exit_command(HandoffAgent::Codex), Some("/quit"));
    assert_eq!(exit_command(HandoffAgent::Antigravity), None);
}

#[test]
fn fresh_and_resume_launch_commands() {
    let id = "0199b2c4-6f1e-7a30-9d1e-1a2b3c4d5e6f";
    assert_eq!(launch_command(HandoffAgent::Claude, None), "claude");
    assert_eq!(launch_command(HandoffAgent::Codex, None), "codex");
    assert_eq!(
        launch_command(HandoffAgent::Claude, Some(id)),
        format!("claude --resume {id}")
    );
    assert_eq!(
        launch_command(HandoffAgent::Codex, Some(id)),
        format!("codex resume {id}")
    );
}

#[test]
fn other_agents_launch_by_program_and_resume_only_where_known() {
    let id = "abc123";
    assert_eq!(launch_command(HandoffAgent::Antigravity, None), "agy");
    assert_eq!(
        launch_command(HandoffAgent::Antigravity, Some(id)),
        "agy --resume abc123"
    );
    assert_eq!(
        launch_command(HandoffAgent::Cursor, Some(id)),
        "cursor-agent --resume abc123"
    );
    assert_eq!(launch_command(HandoffAgent::Gemini, Some(id)), "gemini");
    assert_eq!(launch_command(HandoffAgent::OpenCode, Some(id)), "opencode");
    assert_eq!(launch_command(HandoffAgent::Kiro, None), "kiro-cli");
}

#[test]
fn every_handoff_agent_round_trips_through_cli_agent() {
    for agent in HandoffAgent::ALL {
        assert_eq!(HandoffAgent::from_cli_agent(agent.cli_agent()), Some(agent));
        assert!(agent.cli_agent().icon().is_some(), "{agent:?} has no icon");
        assert!(!agent.program().is_empty());
    }
}

#[test]
fn unsafe_session_ids_start_fresh() {
    for id in ["", "abc; rm -rf ~", "$(whoami)", "a b"] {
        assert_eq!(launch_command(HandoffAgent::Codex, Some(id)), "codex");
    }
}

#[test]
fn prefill_puts_unsent_text_after_the_instruction() {
    let path = Path::new("/state/handoffs/20261212-100000-claude-to-codex.md");
    let instruction = "Continue from the handoff in /state/handoffs/20261212-100000-claude-to-codex.md: \
         read it, then pick up where the previous agent stopped.";
    assert_eq!(rich_input_prefill(path, None), instruction);
    assert_eq!(rich_input_prefill(path, Some("  \n")), instruction);
    assert_eq!(
        rich_input_prefill(path, Some("also check CI\n")),
        format!("{instruction}\n\nalso check CI")
    );
}
