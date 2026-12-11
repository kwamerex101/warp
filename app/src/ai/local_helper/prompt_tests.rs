use ai_types::WarpAiOsContext;

use super::*;
use crate::ai::predict::generate_ai_input_suggestions::{CommandContext, ContextMessageInput};

fn execution_context() -> WarpAiExecutionContext {
    WarpAiExecutionContext {
        os: WarpAiOsContext {
            category: Some("MacOS".to_owned()),
            distribution: None,
        },
        shell_name: "zsh".to_owned(),
        shell_version: None,
    }
}

fn message(input: &str, pwd: &str, exit_code: i64) -> ContextMessageInput {
    ContextMessageInput {
        input: input.to_owned(),
        output: "secret file contents".to_owned(),
        context: CommandContext {
            pwd: Some(pwd.to_owned()),
            git_branch: Some("main".to_owned()),
            exit_code,
        },
    }
}

#[test]
fn next_command_context_keeps_recent_commands_and_the_last_block() {
    let messages = (0..12)
        .map(|index| message(&format!("cmd{index}"), &format!("/dir{index}"), index))
        .collect();
    let context = NextCommandContext {
        history_contexts: vec![],
        ai_execution_context: execution_context(),
        context_messages: messages,
    };
    let prompt_context = NextCommandPromptContext::from_next_command_context(&context);
    assert_eq!(
        prompt_context,
        NextCommandPromptContext {
            recent_commands: (4..12).map(|index| format!("cmd{index}")).collect(),
            cwd: Some("/dir11".to_owned()),
            git_branch: Some("main".to_owned()),
            last_exit_code: Some(11),
            shell: Some("zsh".to_owned()),
            os: Some("MacOS".to_owned()),
        }
    );
}

#[test]
fn next_command_prompt_lists_context_without_output() {
    let context = NextCommandContext {
        history_contexts: vec![],
        ai_execution_context: execution_context(),
        context_messages: vec![message("git add -A", "/repo", 0)],
    };
    let prompt = next_command_prompt(&NextCommandPromptContext::from_next_command_context(
        &context,
    ));
    assert!(prompt.contains("exactly one shell command line"));
    assert!(prompt.contains("Shell: zsh\n"));
    assert!(prompt.contains("Working directory: /repo\n"));
    assert!(prompt.contains("Git branch: main\n"));
    assert!(prompt.contains("Recent commands, oldest first:\ngit add -A\n"));
    assert!(prompt.contains("Exit code of the last command: 0\n"));
    assert!(!prompt.contains("secret file contents"));
}

#[test]
fn next_command_prompt_handles_no_history() {
    let prompt = next_command_prompt(&NextCommandPromptContext::default());
    assert!(prompt.contains("Recent commands: none\n"));
    assert!(!prompt.contains("Exit code"));
}

#[test]
fn prompts_redact_secret_assignments() {
    let prompt_context = NextCommandPromptContext {
        recent_commands: vec![
            "export GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789".to_owned(),
            "AWS_SECRET_ACCESS_KEY='abc def' aws s3 ls".to_owned(),
            "PATH=/usr/bin ls".to_owned(),
        ],
        ..Default::default()
    };
    let prompt = next_command_prompt(&prompt_context);
    assert!(prompt.contains("export GITHUB_TOKEN=<redacted>\n"));
    assert!(prompt.contains("AWS_SECRET_ACCESS_KEY=<redacted> aws s3 ls\n"));
    assert!(prompt.contains("PATH=/usr/bin ls\n"));
    assert!(!prompt.contains("ghp_"));

    let search = command_search_prompt("use API_KEY=sk-123 to call curl", None);
    assert!(search.contains("API_KEY=<redacted>"));
}

#[test]
fn command_search_prompt_asks_for_json() {
    let prompt = command_search_prompt("  list big files  ", Some(&execution_context()));
    assert!(prompt.contains("JSON array of 1 to 3 objects"));
    assert!(prompt.contains("Shell: zsh\nOS: MacOS\n"));
    assert!(prompt.ends_with("Request: list big files\n"));
}

#[test]
fn code_review_prompt_includes_branch_commits_and_diff() {
    let request = GenerateCodeReviewContentRequest {
        output_type: OutputType::PrTitle,
        diff: "+fn main() {}\n".to_owned(),
        branch_name: "feature/x".to_owned(),
        commit_messages: vec!["Add main".to_owned()],
    };
    let prompt = code_review_prompt(&request);
    assert!(prompt.starts_with("Write a pull request title"));
    assert!(prompt.contains("Branch: feature/x\n"));
    assert!(prompt.contains("- Add main\n"));
    assert!(prompt.ends_with("Diff:\n+fn main() {}\n"));
}

#[test]
fn truncate_diff_cuts_on_a_char_boundary_with_a_note() {
    assert_eq!(truncate_diff("short", 10), "short");
    let diff = "ééééé";
    let truncated = truncate_diff(diff, 5);
    assert!(truncated.starts_with("éé\n"));
    assert!(truncated.contains("showing the first 4 of 10 bytes"));
}

#[test]
fn code_review_prompt_truncates_large_diffs() {
    let request = GenerateCodeReviewContentRequest {
        output_type: OutputType::CommitMessage,
        diff: "+x\n".repeat(MAX_DIFF_BYTES),
        branch_name: String::new(),
        commit_messages: vec![],
    };
    let prompt = code_review_prompt(&request);
    assert!(prompt.len() < MAX_DIFF_BYTES + 1024);
    assert!(prompt.contains("[Diff truncated"));
    assert!(!prompt.contains("Branch:"));
}

#[test]
fn prompt_completion_prompt_sends_no_output() {
    let prompt = prompt_completion_prompt(
        "refactor the conn",
        Some("export API_TOKEN=abc123 && cargo test"),
        Some("/repo"),
    );
    assert!(prompt.contains("at most 15 words"));
    assert!(prompt.contains("Working directory: /repo\n"));
    assert!(prompt.contains("Last shell command: export API_TOKEN=<redacted> && cargo test\n"));
    assert!(prompt.ends_with("Typed so far: refactor the conn\n"));
    assert!(!prompt_completion_prompt("x", None, None).contains("Last shell command"));
}
