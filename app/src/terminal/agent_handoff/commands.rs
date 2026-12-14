//! What gets typed into the pane to exit, launch and prompt an agent.

use std::path::Path;

use super::HandoffAgent;

/// The slash command that quits the agent, or `None` when it isn't known and Ctrl-C is used.
pub fn exit_command(agent: HandoffAgent) -> Option<&'static str> {
    match agent {
        HandoffAgent::Claude => Some("/exit"),
        // Codex also accepts `/exit`; `/quit` is its primary name.
        HandoffAgent::Codex => Some("/quit"),
        HandoffAgent::Gemini
        | HandoffAgent::Antigravity
        | HandoffAgent::Grok
        | HandoffAgent::OpenCode
        | HandoffAgent::Copilot
        | HandoffAgent::Cursor
        | HandoffAgent::Amp
        | HandoffAgent::Droid
        | HandoffAgent::Goose
        | HandoffAgent::Kiro
        | HandoffAgent::Auggie
        | HandoffAgent::Pi
        | HandoffAgent::OhMyPi
        | HandoffAgent::Muse => None,
    }
}

/// The shell command that starts `agent`, resuming `session_id` when it is usable.
pub fn launch_command(agent: HandoffAgent, session_id: Option<&str>) -> String {
    let program = agent.program();
    match session_id.filter(|id| is_safe_session_id(id)) {
        Some(id) => match agent {
            HandoffAgent::Claude | HandoffAgent::Antigravity | HandoffAgent::Cursor => {
                format!("{program} --resume {id}")
            }
            HandoffAgent::Codex => format!("{program} resume {id}"),
            // Resume flags not yet confirmed for these; they start a new session.
            HandoffAgent::Gemini
            | HandoffAgent::Grok
            | HandoffAgent::OpenCode
            | HandoffAgent::Copilot
            | HandoffAgent::Amp
            | HandoffAgent::Droid
            | HandoffAgent::Goose
            | HandoffAgent::Kiro
            | HandoffAgent::Auggie
            | HandoffAgent::Pi
            | HandoffAgent::OhMyPi
            | HandoffAgent::Muse => program.to_owned(),
        },
        None => program.to_owned(),
    }
}

/// Only ids that need no shell quoting are typed into the shell.
pub(crate) fn is_safe_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The Rich Input text the new agent is offered, ahead of whatever the user hadn't sent.
pub fn rich_input_prefill(handoff_path: &Path, unsent: Option<&str>) -> String {
    let instruction = format!(
        "Continue from the handoff in {}: read it, then pick up where the previous agent stopped.",
        handoff_path.display()
    );
    match unsent.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => format!("{instruction}\n\n{text}"),
        None => instruction,
    }
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
