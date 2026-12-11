//! Prompts for the local AI helper. Each asks for a bare answer that `parse` can check strictly.
//! Command context passes through secret redaction first.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::LazyLock;

use ai_types::WarpAiExecutionContext;
use regex::Regex;

use crate::ai::generate_code_review_content::api::{GenerateCodeReviewContentRequest, OutputType};
use crate::ai::predict::generate_ai_input_suggestions::NextCommandContext;
use crate::server::telemetry::secret_redaction::redact_secrets_in_string;

const MAX_RECENT_COMMANDS: usize = 8;
/// About 60 KB of diff keeps a prompt quick for the smallest models.
pub(super) const MAX_DIFF_BYTES: usize = 60 * 1024;

/// `NAME=value` where the name suggests a credential, as in `export GITHUB_TOKEN=…`.
static SECRET_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b([A-Z0-9_]*(?:SECRET|TOKEN|PASSWORD|PASSWD|PASSPHRASE|API_?KEY|ACCESS_?KEY|PRIVATE_?KEY|CREDENTIALS?|AUTH)[A-Z0-9_]*)=("[^"]*"|'[^']*'|\S+)"#,
    )
    .expect("secret assignment pattern compiles")
});

/// The context a next-command prompt is built from: commands only, never their output.
#[derive(Debug, Default, PartialEq)]
pub struct NextCommandPromptContext {
    /// Oldest first.
    pub recent_commands: Vec<String>,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    pub last_exit_code: Option<i64>,
    pub shell: Option<String>,
    pub os: Option<String>,
}

impl NextCommandPromptContext {
    pub fn from_next_command_context(context: &NextCommandContext) -> Self {
        let messages = &context.context_messages;
        let recent = &messages[messages.len().saturating_sub(MAX_RECENT_COMMANDS)..];
        let last = recent.last().map(|message| &message.context);
        let (shell, os) = describe_execution_context(&context.ai_execution_context);
        Self {
            recent_commands: recent
                .iter()
                .map(|message| message.input.trim().to_owned())
                .filter(|command| !command.is_empty())
                .collect(),
            cwd: last.and_then(|context| context.pwd.clone()),
            git_branch: last.and_then(|context| context.git_branch.clone()),
            last_exit_code: last.map(|context| context.exit_code),
            shell,
            os,
        }
    }
}

pub fn next_command_prompt(context: &NextCommandPromptContext) -> String {
    let mut prompt = String::from(
        "Predict the next shell command the user will run. Reply with exactly one shell command \
         line and nothing else: no explanation, no quotes, no code fences.\n",
    );
    push_environment(&mut prompt, context.shell.as_deref(), context.os.as_deref());
    if let Some(cwd) = &context.cwd {
        let _ = writeln!(prompt, "Working directory: {}", redact(cwd));
    }
    if let Some(branch) = &context.git_branch {
        let _ = writeln!(prompt, "Git branch: {}", redact(branch));
    }
    if context.recent_commands.is_empty() {
        prompt.push_str("Recent commands: none\n");
    } else {
        prompt.push_str("Recent commands, oldest first:\n");
        for command in &context.recent_commands {
            let _ = writeln!(prompt, "{}", redact(command));
        }
    }
    if let Some(exit_code) = context.last_exit_code {
        let _ = writeln!(prompt, "Exit code of the last command: {exit_code}");
    }
    prompt
}

pub fn command_search_prompt(
    query: &str,
    execution_context: Option<&WarpAiExecutionContext>,
) -> String {
    let mut prompt = String::from(
        "Turn the request below into shell commands. Reply with only a JSON array of 1 to 3 \
         objects, most likely first, each {\"command\": \"<one shell command line>\", \
         \"description\": \"<one short line>\"}. No prose, no code fences.\n",
    );
    if let Some(context) = execution_context {
        let (shell, os) = describe_execution_context(context);
        push_environment(&mut prompt, shell.as_deref(), os.as_deref());
    }
    let _ = writeln!(prompt, "Request: {}", redact(query.trim()));
    prompt
}

/// Asks for the rest of a prompt the user is typing to a coding agent. Only the partial text,
/// the last command line and the working directory go in, never command output.
pub fn prompt_completion_prompt(
    partial: &str,
    last_command: Option<&str>,
    cwd: Option<&str>,
) -> String {
    let mut prompt = String::from(
        "Complete the request the user is typing to a coding agent. Reply with only the whole \
         request on one line, starting with exactly the text typed so far and adding at most 15 \
         words. No quotes, no explanation.\n",
    );
    if let Some(cwd) = cwd {
        let _ = writeln!(prompt, "Working directory: {}", redact(cwd));
    }
    if let Some(command) = last_command
        .map(str::trim)
        .filter(|command| !command.is_empty())
    {
        let _ = writeln!(prompt, "Last shell command: {}", redact(command));
    }
    let _ = writeln!(prompt, "Typed so far: {}", redact(partial));
    prompt
}

pub fn code_review_prompt(request: &GenerateCodeReviewContentRequest) -> String {
    let instruction = match request.output_type {
        OutputType::CommitMessage => {
            "Write a git commit message for the diff below: a subject line under 72 characters \
             in the imperative mood, then, only if it helps, a blank line and a short body. \
             Reply with only the message."
        }
        OutputType::PrTitle => {
            "Write a pull request title for the changes below, under 72 characters. Reply with \
             only the title."
        }
        OutputType::PrDescription => {
            "Write a pull request description in Markdown for the changes below: one short \
             summary paragraph, then a bullet list of the main changes. Reply with only the \
             description."
        }
    };
    let mut prompt = format!("{instruction}\n");
    if !request.branch_name.is_empty() {
        let _ = writeln!(prompt, "Branch: {}", redact(&request.branch_name));
    }
    if !request.commit_messages.is_empty() {
        prompt.push_str("Commit messages on the branch:\n");
        for message in &request.commit_messages {
            let _ = writeln!(prompt, "- {}", redact(message.trim()));
        }
    }
    prompt.push_str("Diff:\n");
    prompt.push_str(&redact(&truncate_diff(&request.diff, MAX_DIFF_BYTES)));
    prompt
}

/// `diff` cut to at most `max_bytes` on a character boundary, with a note when it was cut.
pub(super) fn truncate_diff(diff: &str, max_bytes: usize) -> Cow<'_, str> {
    if diff.len() <= max_bytes {
        return Cow::Borrowed(diff);
    }
    let mut end = max_bytes;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    Cow::Owned(format!(
        "{}\n[Diff truncated: showing the first {end} of {} bytes.]\n",
        &diff[..end],
        diff.len()
    ))
}

/// `text` with credential-looking assignments and detected secrets masked.
pub(super) fn redact(text: &str) -> String {
    let mut redacted = SECRET_ASSIGNMENT
        .replace_all(text, "$1=<redacted>")
        .into_owned();
    redact_secrets_in_string(&mut redacted);
    redacted
}

fn describe_execution_context(
    context: &WarpAiExecutionContext,
) -> (Option<String>, Option<String>) {
    let shell = Some(context.shell_name.clone()).filter(|name| !name.is_empty());
    let os = match (&context.os.category, &context.os.distribution) {
        (Some(category), Some(distribution)) => Some(format!("{category} ({distribution})")),
        (Some(name), None) | (None, Some(name)) => Some(name.clone()),
        (None, None) => None,
    };
    (shell, os)
}

fn push_environment(prompt: &mut String, shell: Option<&str>, os: Option<&str>) {
    if let Some(shell) = shell {
        let _ = writeln!(prompt, "Shell: {shell}");
    }
    if let Some(os) = os {
        let _ = writeln!(prompt, "OS: {os}");
    }
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
