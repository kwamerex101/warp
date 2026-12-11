use super::*;

#[test]
fn select_cli_prefers_the_backend_cli() {
    assert_eq!(
        select_cli(LocalHelperCli::Claude, |_| true),
        Some(LocalHelperCli::Claude)
    );
    assert_eq!(
        select_cli(LocalHelperCli::Codex, |_| true),
        Some(LocalHelperCli::Codex)
    );
}

#[test]
fn select_cli_falls_back_to_the_other_cli() {
    assert_eq!(
        select_cli(LocalHelperCli::Claude, |cli| cli == LocalHelperCli::Codex),
        Some(LocalHelperCli::Codex)
    );
    assert_eq!(
        select_cli(LocalHelperCli::Codex, |cli| cli == LocalHelperCli::Claude),
        Some(LocalHelperCli::Claude)
    );
    assert_eq!(select_cli(LocalHelperCli::Claude, |_| false), None);
}

#[test]
fn cli_follows_the_agent_backend() {
    for backend in LocalAgentBackend::ALL {
        assert_eq!(LocalHelperCli::for_backend(backend).backend(), backend);
    }
    assert_eq!(
        LocalHelperCli::for_backend(LocalAgentBackend::Claude).model(),
        "claude-haiku-5-5"
    );
    assert_eq!(
        LocalHelperCli::for_backend(LocalAgentBackend::Codex).model(),
        "gpt-6-luna"
    );
}

#[test]
fn claude_args_disable_tools_sessions_and_hooks() {
    let args = LocalHelperCli::Claude.args(Path::new("/tmp"));
    let args: Vec<&str> = args.iter().map(|arg| arg.to_str().unwrap()).collect();
    assert_eq!(args[0], "-p");
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--model", "claude-haiku-5-5"])
    );
    assert!(args.windows(2).any(|pair| pair == ["--tools", ""]));
    assert!(args.contains(&"--no-session-persistence"));
    assert!(args.contains(&"--strict-mcp-config"));
    assert!(!args.contains(&"--bare"));
}

#[test]
fn codex_args_read_the_prompt_from_stdin_in_a_read_only_sandbox() {
    let args = LocalHelperCli::Codex.args(Path::new("/tmp/work"));
    let args: Vec<&str> = args.iter().map(|arg| arg.to_str().unwrap()).collect();
    assert_eq!(args[0], "exec");
    assert!(args.windows(2).any(|pair| pair == ["-m", "gpt-6-luna"]));
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--sandbox", "read-only"])
    );
    assert!(args.contains(&"--ephemeral"));
    assert_eq!(args[args.len() - 3..], ["-C", "/tmp/work", "-"]);
}

#[test]
fn helper_is_available_only_in_local_only_builds_with_everything_on() {
    assert!(is_helper_available(true, true, true, true));
    // Default builds keep the Warp AI server path.
    assert!(!is_helper_available(false, true, true, true));
    assert!(!is_helper_available(true, false, true, true));
    assert!(!is_helper_available(true, true, false, true));
    assert!(!is_helper_available(true, true, true, false));
}

#[test]
fn feature_timeouts_and_debounce() {
    assert_eq!(
        LocalHelperFeature::NextCommand.timeout(),
        COMPLETION_TIMEOUT
    );
    assert_eq!(
        LocalHelperFeature::CommitMessage.timeout(),
        CODE_REVIEW_TIMEOUT
    );
    assert_eq!(
        LocalHelperFeature::CommandSearch.debounce(),
        Some(COMMAND_SEARCH_DEBOUNCE)
    );
    assert_eq!(LocalHelperFeature::NextCommand.debounce(), None);
    assert_eq!(
        LocalHelperFeature::PromptCompletion.debounce(),
        Some(PROMPT_COMPLETION_DEBOUNCE)
    );
}

#[test]
fn stderr_tail_keeps_the_last_lines() {
    let stderr = (1..=8)
        .map(|line| format!("line {line}\n"))
        .collect::<String>();
    assert_eq!(
        stderr_tail(stderr.as_bytes()),
        "line 4\nline 5\nline 6\nline 7\nline 8"
    );
}

/// Runs one real completion and prints its latency. Uses the subscription, so it is ignored by
/// default: `LOCAL_HELPER_SMOKE_CLI=codex cargo test -p warp --lib local_helper_smoke -- --ignored
/// --nocapture` (defaults to Claude).
#[test]
#[ignore]
fn local_helper_smoke() {
    let cli = match std::env::var("LOCAL_HELPER_SMOKE_CLI").as_deref() {
        Ok("codex") => LocalHelperCli::Codex,
        _ => LocalHelperCli::Claude,
    };
    let path_env = std::env::var("PATH").ok();
    let program = find_cli(cli, path_env.as_deref()).expect("the CLI is installed");
    let prompt = next_command_prompt(&NextCommandPromptContext {
        recent_commands: vec!["git status".to_owned(), "git add -A".to_owned()],
        cwd: Some("/tmp/project".to_owned()),
        last_exit_code: Some(0),
        shell: Some("zsh".to_owned()),
        ..Default::default()
    });
    let started = instant::Instant::now();
    let output = futures::executor::block_on(run_cli(cli, &program, path_env.as_deref(), &prompt))
        .expect("the CLI answers");
    let elapsed = started.elapsed();
    println!("{cli:?} answered in {elapsed:?}: {output:?}");
    assert!(
        single_command_line(&output).is_some(),
        "not one command: {output:?}"
    );
}

#[test]
fn prompt_autosuggestions_need_the_local_only_build_and_the_toggle() {
    assert!(is_prompt_autosuggestions_available(true, true, true));
    assert!(!is_prompt_autosuggestions_available(false, true, true));
    assert!(!is_prompt_autosuggestions_available(true, false, true));
    assert!(!is_prompt_autosuggestions_available(true, true, false));
}
