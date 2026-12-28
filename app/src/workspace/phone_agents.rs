//! Registers the phone MCP server (`lazy-terminal phone-mcp`) with Claude Code and Codex.

use crate::workspace::panel_agents::spec_for_exe;
use crate::workspace::view::browser::agents::McpServerSpec;
use crate::workspace::view::browser::model::agents_toast;

const PHONE_MCP_NAME: &str = "lazy-terminal-phone";

pub(crate) const NOT_FOUND_TOAST: &str =
    "Couldn't find this app's executable to register the phone tools";

pub fn phone_spec() -> Option<McpServerSpec> {
    spec_for_exe(PHONE_MCP_NAME, "phone-mcp", &std::env::current_exe().ok()?)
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
