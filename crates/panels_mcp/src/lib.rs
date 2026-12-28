//! A Model Context Protocol server that lets an external agent harness use Lazy Terminal's Browser
//! and Notes side panels.

mod cdp;
pub mod notes;
mod open;
mod page;
mod server;

use std::path::PathBuf;

/// The name the server introduces itself by.
pub const SERVER_NAME: &str = "lazy-terminal-panels";

/// Configuration for a panels MCP server.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelsMcpConfig {
    /// The file behind the Notes panel.
    pub notes_path: PathBuf,
    /// The DevTools port of the Browser panel's browser.
    pub cdp_port: u16,
    /// The URL scheme the running app handles.
    pub url_scheme: String,
    /// The app to send deep links to. `None` leaves the choice to the system.
    pub app_bundle: Option<PathBuf>,
}

/// Serves the panel tools over MCP on stdin and stdout until the client disconnects or the process
/// is asked to terminate.
pub fn run_stdio(config: PanelsMcpConfig) -> anyhow::Result<()> {
    phone_mcp::serve_stdio(server::PanelsMcpServer::new(config), "panels")
}
