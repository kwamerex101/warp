use std::path::PathBuf;

use clap::Args;

/// Options for serving the Browser and Notes side panels to an external agent harness over MCP.
#[derive(Debug, Clone, Args)]
pub struct PanelsMcpArgs {
    /// The DevTools port of the Browser panel's browser.
    #[arg(long, default_value_t = 9339)]
    pub cdp_port: u16,

    /// The Notes panel's file. Defaults to the scratchpad under the home directory.
    #[arg(long)]
    pub notes_path: Option<PathBuf>,
}
