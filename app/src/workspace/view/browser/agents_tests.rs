use super::*;

const EXPECTED_TABLE: &str = "[mcp_servers.warposs-browser]\ncommand = \"npx\"\nargs = [\"-y\", \"chrome-devtools-mcp@1.16.0\", \"--browser-url=http://127.0.0.1:9339\"]\n";

fn table_count(config: &str) -> usize {
    config.matches("[mcp_servers.warposs-browser]").count()
}

#[test]
fn mcp_args_are_pinned() {
    assert_eq!(
        mcp_args(),
        vec![
            "-y",
            "chrome-devtools-mcp@1.16.0",
            "--browser-url=http://127.0.0.1:9339"
        ]
    );
}

#[test]
fn adds_server_to_empty_config() {
    let updated = codex_config_with_server("", &browser_spec()).unwrap();
    assert_eq!(updated, EXPECTED_TABLE);
    assert!(codex_has_server(&updated, &browser_spec()));
}

#[test]
fn adds_server_preserving_comments_and_other_servers() {
    let existing = "# my settings\nmodel = \"gpt-5\" # trailing\n\n[mcp_servers.other]\n# keep me\ncommand = \"other-cmd\"\nargs = [\"a\"]\n";
    let updated = codex_config_with_server(existing, &browser_spec()).unwrap();
    assert!(updated.starts_with(existing));
    assert!(updated.contains("# keep me"));
    assert!(updated.contains("# trailing"));
    assert!(updated.contains(EXPECTED_TABLE));
}

#[test]
fn connect_is_idempotent() {
    let once = codex_config_with_server("model = \"x\"\n", &browser_spec()).unwrap();
    let twice = codex_config_with_server(&once, &browser_spec()).unwrap();
    assert_eq!(table_count(&twice), 1);
    assert_eq!(once, twice);
}

#[test]
fn replaces_stale_args() {
    let existing = "[mcp_servers.warposs-browser]\n# note\ncommand = \"node\"\nargs = [\"old\"]\n\n[mcp_servers.other]\ncommand = \"x\"\n";
    let updated = codex_config_with_server(existing, &browser_spec()).unwrap();
    assert_eq!(table_count(&updated), 1);
    assert!(updated.contains("command = \"npx\""));
    assert!(!updated.contains("old"));
    assert!(!updated.contains("\"node\""));
    assert!(updated.contains("# note"));
    assert!(updated.contains("[mcp_servers.other]"));
}

#[test]
fn remove_drops_only_our_table() {
    let existing = "# top\n[mcp_servers.other]\ncommand = \"x\"\n\n[mcp_servers.warposs-browser]\ncommand = \"npx\"\nargs = [\"-y\"]\n\n[mcp_servers.third]\ncommand = \"y\"\n";
    let updated = codex_config_with_server(existing, &browser_spec())
        .and_then(|with| codex_config_without_server(&with, &browser_spec()))
        .unwrap();
    assert!(!codex_has_server(&updated, &browser_spec()));
    assert!(updated.contains("# top"));
    assert!(updated.contains("[mcp_servers.other]"));
    assert!(updated.contains("[mcp_servers.third]"));
}

#[test]
fn remove_when_absent_is_unchanged() {
    let existing = "# c\nmodel = \"x\"\n\n[mcp_servers.other]\ncommand = \"x\"\n";
    assert_eq!(
        codex_config_without_server(existing, &browser_spec()).unwrap(),
        existing
    );
}

#[test]
fn has_server_detects_table() {
    assert!(!codex_has_server("", &browser_spec()));
    assert!(!codex_has_server(
        "[mcp_servers.other]\ncommand = \"x\"\n",
        &browser_spec()
    ));
    assert!(codex_has_server(EXPECTED_TABLE, &browser_spec()));
    assert!(!codex_has_server("not = [valid", &browser_spec()));
}

#[test]
fn malformed_toml_is_error() {
    assert!(codex_config_with_server("not = [valid", &browser_spec()).is_err());
    assert!(codex_config_without_server("not = [valid", &browser_spec()).is_err());
}

#[test]
fn mcp_servers_of_wrong_type_is_error() {
    assert!(codex_config_with_server("mcp_servers = 3\n", &browser_spec()).is_err());
}

#[test]
fn writes_backup_and_updates_file_keeping_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "# hi\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    write_codex_config(&path, |existing| {
        codex_config_with_server(existing, &browser_spec())
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("config.toml.bak-warposs")).unwrap(),
        "# hi\n"
    );
    assert!(codex_has_server(
        &std::fs::read_to_string(&path).unwrap(),
        &browser_spec()
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn write_creates_missing_config_without_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    write_codex_config(&path, |existing| {
        codex_config_with_server(existing, &browser_spec())
    })
    .unwrap();
    assert!(codex_has_server(
        &std::fs::read_to_string(&path).unwrap(),
        &browser_spec()
    ));
    assert!(!dir.path().join("config.toml.bak-warposs").exists());
}

#[test]
fn write_leaves_malformed_file_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "not = [valid").unwrap();
    assert!(
        write_codex_config(&path, |existing| {
            codex_config_with_server(existing, &browser_spec())
        })
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not = [valid");
}

#[test]
fn last_stderr_line_is_reported() {
    assert_eq!(
        last_message_line(b"warn\n\nreal failure \n\n", b""),
        Some("real failure".to_owned())
    );
    assert_eq!(
        last_message_line(b"", b"out only\n"),
        Some("out only".to_owned())
    );
    assert_eq!(last_message_line(b" \n", b""), None);
}

#[test]
fn browser_spec_is_unchanged() {
    assert_eq!(
        browser_spec(),
        McpServerSpec {
            name: "warposs-browser",
            command: "npx".to_owned(),
            args: mcp_args(),
        }
    );
}

#[test]
fn codex_config_with_server_writes_given_spec() {
    let spec = McpServerSpec {
        name: "lazy-terminal-phone",
        command: "/Applications/Lazy Terminal.app/Contents/MacOS/lazy-terminal".to_owned(),
        args: vec!["phone-mcp".to_owned()],
    };
    let existing = codex_config_with_server("", &browser_spec()).unwrap();
    let updated = codex_config_with_server(&existing, &spec).unwrap();
    assert_eq!(
        updated,
        format!(
            "{existing}\n[mcp_servers.lazy-terminal-phone]\ncommand = \"/Applications/Lazy Terminal.app/Contents/MacOS/lazy-terminal\"\nargs = [\"phone-mcp\"]\n"
        )
    );
    assert!(updated.starts_with(&existing));
    assert!(codex_has_server(&updated, &spec));
    assert!(codex_has_server(&updated, &browser_spec()));
}

#[test]
fn removing_one_server_leaves_the_other() {
    let spec = McpServerSpec {
        name: "lazy-terminal-phone",
        command: "/bin/lt".to_owned(),
        args: vec!["phone-mcp".to_owned()],
    };
    let both = codex_config_with_server(
        &codex_config_with_server("[mcp_servers.imirror]\ncommand = \"x\"\n", &browser_spec())
            .unwrap(),
        &spec,
    )
    .unwrap();
    let updated = codex_config_without_server(&both, &spec).unwrap();
    assert!(!codex_has_server(&updated, &spec));
    assert!(codex_has_server(&updated, &browser_spec()));
    assert!(updated.contains("[mcp_servers.imirror]"));
}

#[test]
fn claude_args_name_the_server_and_append_the_command() {
    let trailing = ["--", "/bin/lt", "phone-mcp"].map(str::to_owned);
    assert_eq!(
        claude_args(&["add"], "lazy-terminal-phone", &trailing),
        [
            "mcp",
            "add",
            "--scope",
            "user",
            "lazy-terminal-phone",
            "--",
            "/bin/lt",
            "phone-mcp"
        ]
    );
}

fn phone_spec(command: &str) -> McpServerSpec {
    McpServerSpec {
        name: "lazy-terminal-phone",
        command: command.to_owned(),
        args: vec!["phone-mcp".to_owned()],
    }
}

fn registered(command: &str) -> RegisteredServer {
    RegisteredServer {
        command: command.to_owned(),
        args: vec!["phone-mcp".to_owned()],
    }
}

#[test]
fn claude_entry_is_added_when_missing() {
    assert_eq!(
        claude_entry_action(&phone_spec("/bin/lt"), false, None),
        ClaudeEntry::Add
    );
}

#[test]
fn claude_entry_with_the_same_command_is_kept() {
    assert_eq!(
        claude_entry_action(&phone_spec("/bin/lt"), true, Some(registered("/bin/lt"))),
        ClaudeEntry::Keep
    );
}

#[test]
fn claude_entry_with_another_absolute_command_is_replaced() {
    assert_eq!(
        claude_entry_action(&phone_spec("/new/lt"), true, Some(registered("/old/lt"))),
        ClaudeEntry::Replace(registered("/old/lt"))
    );
}

#[test]
fn claude_entry_whose_command_cannot_be_read_is_kept() {
    assert_eq!(
        claude_entry_action(&phone_spec("/new/lt"), true, None),
        ClaudeEntry::Keep
    );
}

#[test]
fn browser_entry_is_kept_whatever_it_runs() {
    assert_eq!(
        claude_entry_action(
            &browser_spec(),
            true,
            Some(registered("/usr/local/bin/npx"))
        ),
        ClaudeEntry::Keep
    );
}

#[test]
fn registered_server_is_read_from_claude_json() {
    let config = r#"{"mcpServers": {"lazy-terminal-phone": {"type": "stdio", "command": "/old/lt", "args": ["phone-mcp"]}}}"#;
    assert_eq!(
        claude_registered_server(config, "lazy-terminal-phone"),
        Some(registered("/old/lt"))
    );
    assert_eq!(
        claude_registered_server(
            r#"{"mcpServers": {"lazy-terminal-phone": {"command": "/old/lt"}}}"#,
            "lazy-terminal-phone"
        ),
        Some(RegisteredServer {
            command: "/old/lt".to_owned(),
            args: Vec::new(),
        })
    );
    assert_eq!(claude_registered_server(config, "other"), None);
    assert_eq!(claude_registered_server("{}", "lazy-terminal-phone"), None);
    assert_eq!(
        claude_registered_server("not json", "lazy-terminal-phone"),
        None
    );
    for entry in [
        r#"{"command": 5}"#,
        r#"{"command": "/old/lt", "args": "phone-mcp"}"#,
        r#"{"command": "/old/lt", "args": [5]}"#,
    ] {
        let config = format!(r#"{{"mcpServers": {{"lazy-terminal-phone": {entry}}}}}"#);
        assert_eq!(
            claude_registered_server(&config, "lazy-terminal-phone"),
            None,
            "{entry}"
        );
    }
}

/// Runs `replace_claude_entry` against a fake `claude` that answers each call in turn, and
/// returns the result with the argument lists it was called with.
fn replace_with(
    answers: Vec<Result<&'static str, String>>,
) -> (Result<&'static str, String>, Vec<Vec<String>>) {
    let mut answers = std::collections::VecDeque::from(answers);
    let mut calls = Vec::new();
    let result = futures::executor::block_on(replace_claude_entry(
        |args| {
            calls.push(args);
            std::future::ready(answers.pop_front().expect("an unexpected claude call"))
        },
        &phone_spec("/new/lt"),
        &registered("/old/lt"),
    ));
    assert!(answers.is_empty(), "claude calls left unmade: {answers:?}");
    (result, calls)
}

fn add_args(command: &str) -> Vec<String> {
    claude_args(
        &["add"],
        "lazy-terminal-phone",
        &["--", command, "phone-mcp"].map(str::to_owned),
    )
}

fn remove_args() -> Vec<String> {
    claude_args(&["remove"], "lazy-terminal-phone", &[])
}

#[test]
fn replace_removes_then_adds_the_new_command() {
    let (result, calls) = replace_with(vec![Ok(CLAUDE_NAME), Ok(CLAUDE_NAME)]);
    assert_eq!(result, Ok(CLAUDE_NAME));
    assert_eq!(calls, [remove_args(), add_args("/new/lt")]);
}

#[test]
fn failed_remove_stops_before_adding() {
    let (result, calls) = replace_with(vec![Err("no remove".to_owned())]);
    assert_eq!(result, Err("no remove".to_owned()));
    assert_eq!(calls, [remove_args()]);
}

#[test]
fn failed_add_restores_the_previous_entry() {
    let (result, calls) = replace_with(vec![
        Ok(CLAUDE_NAME),
        Err("add broke".to_owned()),
        Ok(CLAUDE_NAME),
    ]);
    assert_eq!(
        result,
        Err("add broke; the previous entry was restored".to_owned())
    );
    assert_eq!(
        calls,
        [remove_args(), add_args("/new/lt"), add_args("/old/lt")]
    );
}

#[test]
fn failed_restore_is_reported() {
    let (result, _calls) = replace_with(vec![
        Ok(CLAUDE_NAME),
        Err("add broke".to_owned()),
        Err("restore broke".to_owned()),
    ]);
    assert_eq!(
        result,
        Err("add broke; restoring the previous entry also failed: restore broke".to_owned())
    );
}
