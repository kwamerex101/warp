//! The MCP server (`lazy-terminal panels-mcp`) that gives agents the browser and notes panels.

use std::path::Path;

use crate::workspace::view::browser::agents::McpServerSpec;

/// A server this app's binary serves as `subcommand`. `None` when the path can't be passed to an
/// agent as a UTF-8 command string.
pub(super) fn spec_for_exe(
    name: &'static str,
    subcommand: &str,
    exe: &Path,
) -> Option<McpServerSpec> {
    Some(McpServerSpec {
        name,
        command: exe.to_str()?.to_owned(),
        args: vec![subcommand.to_owned()],
    })
}

pub fn panels_spec() -> Option<McpServerSpec> {
    spec_for_exe(
        panels_mcp::SERVER_NAME,
        "panels-mcp",
        &std::env::current_exe().ok()?,
    )
}

#[cfg(test)]
#[path = "panel_agents_tests.rs"]
mod tests;
