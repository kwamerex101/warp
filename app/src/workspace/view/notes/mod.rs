//! A global markdown scratchpad in the right panel, stored as a plain file so other tools can
//! read and edit it too.

mod panel;
mod search;
mod store;

pub use panel::{NotesPanelEvent, NotesPanelView};
