//! Live iPhone mirror from iMirror in the right panel. iMirror serves frames and accepts input
//! over an authenticated loopback HTTP API (`specs/imirror-embed.md`); Warp draws the frames.

mod client;
mod input;
mod model;
mod panel;
mod screenshot;
mod surface;

pub use panel::{IMirrorPanelEvent, IMirrorPanelView};
pub use screenshot::screenshot_feedback;
