use std::path::PathBuf;

use clap::Args;

/// Options for serving iPhone control tools to an external agent harness over MCP.
#[derive(Debug, Clone, Args)]
pub struct PhoneMcpArgs {
    /// The WebDriverAgent endpoint that drives the phone.
    #[arg(long, default_value = "http://127.0.0.1:8101")]
    pub wda_url: String,

    /// How long to wait after an action before reading the screen, in milliseconds.
    #[arg(long, default_value_t = 300)]
    pub settle_ms: u64,

    /// Where to save run screenshots. Defaults to a directory under the system's temporary
    /// directory.
    #[arg(long)]
    pub runs_dir: Option<PathBuf>,
}
