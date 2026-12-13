use warpui::keymap::Keystroke;

use super::*;

fn parse(source: &str) -> KeyInput {
    map_keystroke(&Keystroke::parse(source).unwrap())
}

fn key(input: KeyInput) -> CdpKey {
    match input {
        KeyInput::Key(key) => key,
        other => panic!("expected a key, got {other:?}"),
    }
}

#[test]
fn cmd_c_is_copy_panel_command() {
    assert_eq!(parse("cmd-c"), KeyInput::PanelCommand(PanelCommand::Copy));
    assert_eq!(parse("cmd-x"), KeyInput::PanelCommand(PanelCommand::Cut));
    assert_eq!(parse("cmd-v"), KeyInput::PanelCommand(PanelCommand::Paste));
}

#[test]
fn cmd_l_focuses_address_bar() {
    assert_eq!(
        parse("cmd-l"),
        KeyInput::PanelCommand(PanelCommand::FocusAddressBar)
    );
}

#[test]
fn cmd_r_and_brackets_navigate() {
    assert_eq!(parse("cmd-r"), KeyInput::PanelCommand(PanelCommand::Reload));
    assert_eq!(parse("cmd-["), KeyInput::PanelCommand(PanelCommand::Back));
    assert_eq!(
        parse("cmd-]"),
        KeyInput::PanelCommand(PanelCommand::Forward)
    );
}

#[test]
fn cmd_a_sends_select_all() {
    let key = key(parse("cmd-a"));
    assert_eq!(key.commands, vec!["selectAll"]);
    assert_eq!(key.modifiers, 4);
    assert_eq!(key.windows_virtual_key_code, 65);
    assert_eq!(key.code, "KeyA");
}

#[test]
fn cmd_z_undoes_and_cmd_shift_z_redoes() {
    assert_eq!(key(parse("cmd-z")).commands, vec!["undo"]);
    let redo = key(parse("cmd-shift-Z"));
    assert_eq!(redo.commands, vec!["redo"]);
    assert_eq!(redo.modifiers, 4 | 8);
}

#[test]
fn arrow_left_maps_key_code_37() {
    let key = key(parse("left"));
    assert_eq!(key.key, "ArrowLeft");
    assert_eq!(key.windows_virtual_key_code, 37);
    assert_eq!(key.modifiers, 0);
    assert_eq!(key.text, None);
}

#[test]
fn navigation_keys_map_windows_codes() {
    let codes: Vec<u32> = [
        "backspace",
        "tab",
        "enter",
        "escape",
        "pageup",
        "pagedown",
        "end",
        "home",
        "up",
        "right",
        "down",
        "delete",
    ]
    .iter()
    .map(|name| key(parse(name)).windows_virtual_key_code)
    .collect();
    assert_eq!(codes, vec![8, 9, 13, 27, 33, 34, 35, 36, 38, 39, 40, 46]);
}

#[test]
fn enter_carries_carriage_return_text() {
    assert_eq!(key(parse("enter")).text.as_deref(), Some("\r"));
}

#[test]
fn shift_tab_has_shift_modifier() {
    let key = key(parse("shift-tab"));
    assert_eq!(key.key, "Tab");
    assert_eq!(key.modifiers, 8);
}

#[test]
fn plain_char_inserts_text() {
    assert_eq!(parse("a"), KeyInput::InsertText("a".to_owned()));
    assert_eq!(parse("shift-A"), KeyInput::InsertText("A".to_owned()));
    assert_eq!(parse("space"), KeyInput::InsertText(" ".to_owned()));
}

#[test]
fn cmd_t_passes_to_app() {
    assert_eq!(parse("cmd-t"), KeyInput::PassToApp);
    assert_eq!(parse("cmd-shift-R"), KeyInput::PassToApp);
}

#[test]
fn ctrl_chords_and_function_keys_pass_to_app() {
    assert_eq!(parse("ctrl-c"), KeyInput::PassToApp);
    assert_eq!(parse("f5"), KeyInput::PassToApp);
}
