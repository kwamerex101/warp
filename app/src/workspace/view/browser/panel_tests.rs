use warpui::keymap::Keystroke;

use super::{PAGE_EDIT_ACTIONS, PAGE_KEYSTROKES};
use crate::workspace::view::browser::keys::{KeyInput, map_keystroke};

#[test]
fn claimed_keystrokes_never_fall_through_to_the_app() {
    let sources = PAGE_KEYSTROKES
        .into_iter()
        .chain(PAGE_EDIT_ACTIONS.into_iter().map(|(_, key)| key));
    for source in sources {
        let keystroke = Keystroke::parse(source).unwrap();
        assert_ne!(
            map_keystroke(&keystroke),
            KeyInput::PassToApp,
            "{source} is claimed by the page but would be passed to the app"
        );
    }
}
