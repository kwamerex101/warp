//! Feedback for sending a phone screenshot to the chat.

use crate::terminal::view::image_paste::ImagePasteTarget;

/// Toast text after a screenshot was put on the clipboard and offered to the tab's session.
pub fn screenshot_feedback(target: Option<ImagePasteTarget>) -> &'static str {
    match target {
        Some(ImagePasteTarget::Input | ImagePasteTarget::CliAgent) => "Screenshot added to chat",
        None => "Screenshot copied to clipboard",
    }
}

#[cfg(test)]
#[path = "screenshot_tests.rs"]
mod tests;
