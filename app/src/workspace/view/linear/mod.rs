//! The user's Linear issues in the right panel, read through Linear's MCP server after an OAuth
//! sign-in in the browser (`specs/linear-panel.md`). Clicking an issue puts its ID in the active
//! tab's chat.

mod issues;
mod list;
mod mcp;
mod model;
mod oauth;
mod panel;

pub use panel::{LinearPanelEvent, LinearPanelView};
