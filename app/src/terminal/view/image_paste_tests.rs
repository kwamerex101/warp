use super::*;

#[test]
fn visible_input_takes_the_image_when_ai_is_enabled() {
    assert_eq!(
        image_paste_target(true, true, false),
        Some(ImagePasteTarget::Input)
    );
    // A CLI agent's rich input is part of the input box, so it wins over the PTY.
    assert_eq!(
        image_paste_target(true, true, true),
        Some(ImagePasteTarget::Input)
    );
}

#[test]
fn visible_input_without_ai_takes_nothing() {
    assert_eq!(image_paste_target(true, false, false), None);
    assert_eq!(image_paste_target(true, false, true), None);
}

#[test]
fn running_cli_agent_takes_the_image_when_input_is_hidden() {
    assert_eq!(
        image_paste_target(false, true, true),
        Some(ImagePasteTarget::CliAgent)
    );
    assert_eq!(
        image_paste_target(false, false, true),
        Some(ImagePasteTarget::CliAgent)
    );
}

#[test]
fn other_running_programs_take_nothing() {
    assert_eq!(image_paste_target(false, true, false), None);
}

#[test]
fn text_goes_to_the_visible_input_even_without_ai() {
    assert_eq!(
        text_insert_target(true, false),
        Some(ImagePasteTarget::Input)
    );
    assert_eq!(
        text_insert_target(true, true),
        Some(ImagePasteTarget::Input)
    );
}

#[test]
fn text_goes_to_a_running_cli_agent_when_input_is_hidden() {
    assert_eq!(
        text_insert_target(false, true),
        Some(ImagePasteTarget::CliAgent)
    );
    assert_eq!(text_insert_target(false, false), None);
}
