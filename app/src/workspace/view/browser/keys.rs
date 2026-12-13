//! Maps Warp keystrokes to Chrome DevTools Protocol key input.

use warpui::keymap::Keystroke;

const MODIFIER_ALT: u32 = 1;
const MODIFIER_CTRL: u32 = 2;
const MODIFIER_META: u32 = 4;
const MODIFIER_SHIFT: u32 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyInput {
    InsertText(String),
    Key(CdpKey),
    PanelCommand(PanelCommand),
    PassToApp,
}

/// Parameters for `Input.dispatchKeyEvent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CdpKey {
    pub key: String,
    pub code: String,
    pub windows_virtual_key_code: u32,
    pub modifiers: u32,
    pub text: Option<String>,
    /// Editing commands Chrome runs for the key press (`selectAll`, `undo`, `redo`).
    pub commands: Vec<&'static str>,
}

/// Shortcuts the panel handles itself because headless Chrome has no pasteboard or chrome UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelCommand {
    Copy,
    Cut,
    Paste,
    FocusAddressBar,
    Reload,
    Back,
    Forward,
}

pub fn map_keystroke(keystroke: &Keystroke) -> KeyInput {
    if keystroke.cmd {
        return map_cmd_shortcut(keystroke);
    }
    if keystroke.ctrl || keystroke.meta {
        return KeyInput::PassToApp;
    }
    let modifiers = modifier_bits(keystroke);
    if let Some(key) = special_key(&keystroke.key, modifiers) {
        return KeyInput::Key(key);
    }
    let text = if keystroke.key == "space" {
        Some(" ")
    } else {
        Some(keystroke.key.as_str()).filter(|key| key.chars().count() == 1)
    };
    match text {
        Some(text) => KeyInput::InsertText(text.to_owned()),
        None => KeyInput::PassToApp,
    }
}

fn map_cmd_shortcut(keystroke: &Keystroke) -> KeyInput {
    if keystroke.ctrl || keystroke.alt || keystroke.meta {
        return KeyInput::PassToApp;
    }
    let key = keystroke.key.to_ascii_lowercase();
    match (key.as_str(), keystroke.shift) {
        ("c", false) => KeyInput::PanelCommand(PanelCommand::Copy),
        ("x", false) => KeyInput::PanelCommand(PanelCommand::Cut),
        ("v", false) => KeyInput::PanelCommand(PanelCommand::Paste),
        ("l", false) => KeyInput::PanelCommand(PanelCommand::FocusAddressBar),
        ("r", false) => KeyInput::PanelCommand(PanelCommand::Reload),
        ("[", false) => KeyInput::PanelCommand(PanelCommand::Back),
        ("]", false) => KeyInput::PanelCommand(PanelCommand::Forward),
        ("a", false) => editing_key("a", 65, keystroke, "selectAll"),
        ("z", false) => editing_key("z", 90, keystroke, "undo"),
        ("z", true) => editing_key("z", 90, keystroke, "redo"),
        _ => KeyInput::PassToApp,
    }
}

fn editing_key(
    letter: &str,
    windows_virtual_key_code: u32,
    keystroke: &Keystroke,
    command: &'static str,
) -> KeyInput {
    KeyInput::Key(CdpKey {
        key: letter.to_owned(),
        code: format!("Key{}", letter.to_ascii_uppercase()),
        windows_virtual_key_code,
        modifiers: modifier_bits(keystroke),
        text: None,
        commands: vec![command],
    })
}

fn modifier_bits(keystroke: &Keystroke) -> u32 {
    let mut bits = 0;
    if keystroke.alt {
        bits |= MODIFIER_ALT;
    }
    if keystroke.ctrl {
        bits |= MODIFIER_CTRL;
    }
    if keystroke.cmd || keystroke.meta {
        bits |= MODIFIER_META;
    }
    if keystroke.shift {
        bits |= MODIFIER_SHIFT;
    }
    bits
}

fn special_key(name: &str, modifiers: u32) -> Option<CdpKey> {
    let (key, code, windows_virtual_key_code, text) = match name {
        "backspace" => ("Backspace", "Backspace", 8, None),
        "tab" => ("Tab", "Tab", 9, None),
        "enter" | "numpadenter" => ("Enter", "Enter", 13, Some("\r")),
        "escape" => ("Escape", "Escape", 27, None),
        "pageup" => ("PageUp", "PageUp", 33, None),
        "pagedown" => ("PageDown", "PageDown", 34, None),
        "end" => ("End", "End", 35, None),
        "home" => ("Home", "Home", 36, None),
        "left" => ("ArrowLeft", "ArrowLeft", 37, None),
        "up" => ("ArrowUp", "ArrowUp", 38, None),
        "right" => ("ArrowRight", "ArrowRight", 39, None),
        "down" => ("ArrowDown", "ArrowDown", 40, None),
        "delete" => ("Delete", "Delete", 46, None),
        _ => return None,
    };
    Some(CdpKey {
        key: key.to_owned(),
        code: code.to_owned(),
        windows_virtual_key_code,
        modifiers,
        text: text.map(str::to_owned),
        commands: Vec::new(),
    })
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
