//! Usage and API-value estimates for the local Claude Code and Codex, computed from their session
//! logs on this Mac (`specs/ai-stats-panel.md`). Nothing leaves the machine.

mod aggregate;
mod cards;
mod charts;
mod format;
mod indexer;
mod limits;
mod model;
mod panel;
mod parse;
mod pricing;

pub use panel::{AiStatsPanelEvent, AiStatsPanelView};
