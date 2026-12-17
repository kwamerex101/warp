//! A Model Context Protocol server that lets an external agent harness drive an iPhone through
//! WebDriverAgent.

mod capture;
mod guards;
#[allow(
    dead_code,
    reason = "the tool layer that calls the run loop lands in a later task"
)]
mod run;
mod server;
mod stdio;
#[allow(
    dead_code,
    reason = "the tool layer that parses wire steps lands in a later task"
)]
mod steps;
#[cfg(test)]
mod test_util;
#[allow(
    dead_code,
    reason = "the tool layer that consumes the client lands in later tasks"
)]
mod wda;

use std::path::PathBuf;
use std::time::Duration;

pub use server::PhoneMcpServer;
pub use stdio::run_stdio;

/// The name the server introduces itself by.
pub const SERVER_NAME: &str = "lazy-terminal-phone";

/// Configuration for a phone MCP server.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneMcpConfig {
    /// The WebDriverAgent endpoint that drives the phone.
    pub wda_url: String,
    /// How long to wait after an action before reading the screen.
    pub settle: Duration,
    /// Where run screenshots are saved.
    pub runs_dir: PathBuf,
}
