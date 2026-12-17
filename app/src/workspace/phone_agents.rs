//! Registers the phone MCP server (`lazy-terminal phone-mcp`) with Claude Code and Codex.

use std::path::Path;

use crate::workspace::view::browser::agents::McpServerSpec;
use crate::workspace::view::browser::model::agents_toast;

const PHONE_MCP_NAME: &str = "lazy-terminal-phone";

pub(crate) const NOT_FOUND_TOAST: &str =
    "Couldn't find this app's executable to register the phone tools";

/// `None` when the path can't be passed to an agent as a UTF-8 command string.
fn spec_for_exe(exe: &Path) -> Option<McpServerSpec> {
    Some(McpServerSpec {
        name: PHONE_MCP_NAME,
        command: exe.to_str()?.to_owned(),
        args: vec!["phone-mcp".to_owned()],
    })
}

pub fn phone_spec() -> Option<McpServerSpec> {
    spec_for_exe(&std::env::current_exe().ok()?)
}

pub fn connect_toast(results: &[Result<&'static str, String>]) -> String {
    agents_toast(
        results,
        |names| format!("Phone tools added for {names}. Restart running agents to use them."),
        "Couldn't add the phone tools",
    )
}

pub fn disconnect_toast(results: &[Result<&'static str, String>]) -> String {
    agents_toast(
        results,
        |names| format!("Phone tools removed for {names}."),
        "Couldn't remove the phone tools",
    )
}

#[cfg(test)]
#[path = "phone_agents_tests.rs"]
mod tests;
