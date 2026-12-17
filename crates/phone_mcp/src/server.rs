//! The MCP tool surface.

use rmcp::ServerHandler;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};

use crate::{PhoneMcpConfig, SERVER_NAME};

/// An MCP server that drives an iPhone.
#[derive(Clone)]
pub struct PhoneMcpServer {
    config: PhoneMcpConfig,
}

impl PhoneMcpServer {
    pub fn new(config: PhoneMcpConfig) -> Self {
        Self { config }
    }
}

impl ServerHandler for PhoneMcpServer {
    fn get_info(&self) -> ServerConfig {
        log::debug!("Serving phone MCP for {}", self.config.wda_url);
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
    }
}
