//! Pasting a clipboard image into a session programmatically, the way Cmd+V would.

use warpui::{SingletonEntity, ViewContext};

use super::TerminalView;
use crate::settings::AISettings;

/// Where a clipboard image pasted into a session goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImagePasteTarget {
    /// Attached to Warp's input, including a CLI agent's rich input.
    Input,
    /// Handed to the running CLI agent (e.g. Claude Code), which reads the clipboard itself.
    CliAgent,
}

/// Where Cmd+V would put a clipboard image, or `None` when nothing in the session would take it.
pub fn image_paste_target(
    input_box_visible: bool,
    ai_enabled: bool,
    has_cli_agent_session: bool,
) -> Option<ImagePasteTarget> {
    if input_box_visible {
        // The input only attaches images when AI is enabled; otherwise it pastes text.
        return ai_enabled.then_some(ImagePasteTarget::Input);
    }
    has_cli_agent_session.then_some(ImagePasteTarget::CliAgent)
}

impl TerminalView {
    /// Pastes the image on the clipboard into this session through the same path as Cmd+V.
    /// Returns where it went, or `None` without pasting when the session can't take an image.
    pub fn paste_clipboard_image(
        &mut self,
        ctx: &mut ViewContext<Self>,
    ) -> Option<ImagePasteTarget> {
        let input_box_visible = {
            let model = self.model.lock();
            self.is_input_box_visible(&model, ctx)
        };
        let target = image_paste_target(
            input_box_visible,
            AISettings::as_ref(ctx).is_any_ai_enabled(ctx),
            self.has_active_cli_agent_session(ctx),
        )?;
        match target {
            ImagePasteTarget::Input => self
                .input
                .update(ctx, |input, ctx| input.process_paste_event(ctx)),
            ImagePasteTarget::CliAgent => self.paste(false, ctx),
        }
        Some(target)
    }
}

#[cfg(test)]
#[path = "image_paste_tests.rs"]
mod tests;
