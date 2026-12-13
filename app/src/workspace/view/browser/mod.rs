//! Browser panel: a WarpOss-owned headless Chrome streamed into the right panel and shared with
//! agents through `chrome-devtools-mcp` (`specs/browser-panel.md`).

pub(crate) mod agents;
mod cdp;
pub(crate) mod chrome;
mod geometry;
mod keys;
pub(crate) mod model;
mod panel;
pub(crate) mod session;
mod surface;
mod targets;
mod url;

use warpui::{ModelHandle, SingletonEntity as _, View, ViewContext};

use model::BrowserModel;

pub use panel::{BrowserCommand, BrowserPanelEvent, BrowserPanelView};

/// Fixed loopback debugging port so agent settings can point at it.
pub const CDP_PORT: u16 = 9339;

/// The app-wide browser model, created the first time a window needs it.
pub fn model_handle<V: View>(ctx: &mut ViewContext<V>) -> ModelHandle<BrowserModel> {
    if ctx.has_singleton_model::<BrowserModel>() {
        BrowserModel::handle(ctx)
    } else {
        ctx.add_singleton_model(BrowserModel::new)
    }
}
