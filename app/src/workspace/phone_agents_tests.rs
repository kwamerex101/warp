use super::*;

#[test]
fn phone_spec_runs_this_binary_with_phone_mcp() {
    let spec = phone_spec().expect("the test binary has a path");
    assert_eq!(spec.name, "lazy-terminal-phone");
    assert_eq!(
        std::path::PathBuf::from(&spec.command),
        std::env::current_exe().unwrap()
    );
    assert_eq!(spec.args, ["phone-mcp"]);
}

#[test]
fn spec_for_exe_rejects_a_path_that_is_not_utf8() {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff/lt"));
        assert_eq!(spec_for_exe(path), None);
    }
}

#[test]
fn connect_toast_names_the_phone_tools() {
    assert_eq!(
        connect_toast(&[Ok("Claude Code"), Ok("Codex")]),
        "Phone tools added for Claude Code and Codex. Restart running agents to use them."
    );
    assert_eq!(
        connect_toast(&[Err("boom".to_owned())]),
        "Couldn't add the phone tools: boom"
    );
}

#[test]
fn disconnect_toast_names_the_phone_tools() {
    assert_eq!(
        disconnect_toast(&[Ok("Codex")]),
        "Phone tools removed for Codex."
    );
}
