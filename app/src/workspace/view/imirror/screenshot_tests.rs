use super::*;

#[test]
fn feedback_reflects_where_the_screenshot_went() {
    assert_eq!(
        screenshot_feedback(Some(ImagePasteTarget::Input)),
        "Screenshot added to chat"
    );
    assert_eq!(
        screenshot_feedback(Some(ImagePasteTarget::CliAgent)),
        "Screenshot added to chat"
    );
    assert_eq!(screenshot_feedback(None), "Screenshot copied to clipboard");
}
