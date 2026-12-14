//! Extracts a compact digest from a Claude Code transcript or a Codex rollout, reading the file
//! backwards so a huge log costs at most [`READ_BUDGET_BYTES`].

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::Value;

use super::HandoffAgent;
use crate::server::telemetry::secret_redaction::redact_secrets_in_string;

pub const MAX_PROMPTS: usize = 5;
pub const PROMPT_CHAR_CAP: usize = 1_500;
pub const ASSISTANT_CHAR_CAP: usize = 3_000;
pub const MAX_COMMANDS: usize = 10;
pub const COMMAND_CHAR_CAP: usize = 400;
pub const MAX_EDITED_FILES: usize = 40;

const READ_CHUNK_BYTES: usize = 64 * 1024;
const READ_BUDGET_BYTES: u64 = 8 * 1024 * 1024;
/// Longer lines are tool output dumps, never something the digest keeps.
const MAX_LINE_BYTES: usize = 2 * 1024 * 1024;

/// Text the agent harness injects into the user role; none of it was typed by the user.
const INJECTED_PROMPT_PREFIXES: &[&str] = &[
    "<command-name>",
    "<command-message>",
    "<command-args>",
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<local-command-caveat>",
    "<system-reminder>",
    "<bash-input>",
    "<bash-stdout>",
    "<bash-stderr>",
    "<user-prompt-submit-hook>",
    "<task-notification>",
    "<environment_context>",
    "<user_instructions>",
    "<permissions instructions>",
    "<turn_aborted>",
    "<user_shell_command>",
    "# AGENTS.md instructions",
    "Caveat: The messages below were generated",
    "[Request interrupted",
    "This session is being continued from a previous conversation",
];

const CLAUDE_EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];
const CODEX_SHELL_TOOLS: &[&str] = &[
    "shell",
    "shell_command",
    "exec_command",
    "container.exec",
    "local_shell",
];

/// What the handoff file reports about the previous agent's work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptDigest {
    /// Oldest first.
    pub user_prompts: Vec<String>,
    pub last_assistant_text: Option<String>,
    /// Most recently edited first.
    pub edited_files: Vec<String>,
    /// Oldest first.
    pub shell_commands: Vec<String>,
    /// Set when the reader stopped before the start of the file.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    UserPrompt(String),
    AssistantText(String),
    EditedFile(String),
    Command(String),
}

/// Collects entries newest first.
#[derive(Default)]
struct Collector {
    prompts: Vec<String>,
    assistant: Option<String>,
    files: Vec<String>,
    commands: Vec<String>,
}

impl Collector {
    fn take(&mut self, entry: Entry) {
        match entry {
            Entry::UserPrompt(text) => {
                // Codex records each prompt twice (as a response item and as an event).
                if self.prompts.len() < MAX_PROMPTS && self.prompts.last() != Some(&text) {
                    self.prompts.push(text);
                }
            }
            Entry::AssistantText(text) => {
                if self.assistant.is_none() {
                    self.assistant = Some(text);
                }
            }
            Entry::EditedFile(path) => {
                if self.files.len() < MAX_EDITED_FILES && !self.files.contains(&path) {
                    self.files.push(path);
                }
            }
            Entry::Command(command) => {
                if self.commands.len() < MAX_COMMANDS {
                    self.commands.push(command);
                }
            }
        }
    }

    fn finish(self, truncated: bool) -> TranscriptDigest {
        let mut user_prompts = self.prompts;
        user_prompts.reverse();
        let mut shell_commands = self.commands;
        shell_commands.reverse();
        TranscriptDigest {
            user_prompts: user_prompts
                .into_iter()
                .map(|prompt| cap_chars(&mask_secrets(&prompt), PROMPT_CHAR_CAP))
                .collect(),
            last_assistant_text: self
                .assistant
                .map(|text| cap_chars(&mask_secrets(&text), ASSISTANT_CHAR_CAP)),
            edited_files: self.files,
            shell_commands: shell_commands
                .into_iter()
                .map(|command| cap_chars(&mask_command(&command), COMMAND_CHAR_CAP))
                .collect(),
            truncated,
        }
    }
}

/// Reads `path` from the end and digests entries no older than `since`.
pub fn digest_file(
    agent: HandoffAgent,
    path: &Path,
    since: Option<SystemTime>,
) -> io::Result<TranscriptDigest> {
    let file = File::open(path)?;
    let mut lines = ReverseLines::new(file, READ_CHUNK_BYTES, READ_BUDGET_BYTES)?;
    let mut collector = Collector::default();
    let since = since.map(DateTime::<Utc>::from);
    while let Some(line) = lines.next_line()? {
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        match visit_line(agent, text, since) {
            Visit::Entries(entries) => entries
                .into_iter()
                .rev()
                .for_each(|entry| collector.take(entry)),
            Visit::BeforeCutoff => return Ok(collector.finish(true)),
        }
    }
    Ok(collector.finish(lines.stopped_early()))
}

enum Visit {
    Entries(Vec<Entry>),
    BeforeCutoff,
}

fn visit_line(agent: HandoffAgent, line: &str, since: Option<DateTime<Utc>>) -> Visit {
    let line = line.trim();
    if line.is_empty() {
        return Visit::Entries(Vec::new());
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Visit::Entries(Vec::new());
    };
    if let (Some(since), Some(timestamp)) = (since, entry_timestamp(&value))
        && timestamp < since
    {
        return Visit::BeforeCutoff;
    }
    Visit::Entries(match agent {
        HandoffAgent::Claude => claude_entries(&value),
        HandoffAgent::Codex => codex_entries(&value),
        // No transcript format is known for these yet; their handoff carries git state only.
        HandoffAgent::Gemini
        | HandoffAgent::Antigravity
        | HandoffAgent::Grok
        | HandoffAgent::OpenCode
        | HandoffAgent::Copilot
        | HandoffAgent::Cursor
        | HandoffAgent::Amp
        | HandoffAgent::Droid
        | HandoffAgent::Goose
        | HandoffAgent::Kiro
        | HandoffAgent::Auggie
        | HandoffAgent::Pi
        | HandoffAgent::OhMyPi
        | HandoffAgent::Muse => Vec::new(),
    })
}

fn entry_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    let text = value.get("timestamp")?.as_str()?;
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

fn claude_entries(value: &Value) -> Vec<Entry> {
    let is_flagged = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    if is_flagged("isSidechain") || is_flagged("isMeta") || is_flagged("isCompactSummary") {
        return Vec::new();
    }
    let Some(content) = value
        .get("message")
        .and_then(|message| message.get("content"))
    else {
        return Vec::new();
    };
    match value.get("type").and_then(Value::as_str) {
        Some("user") => claude_user_entries(content),
        Some("assistant") => claude_assistant_entries(content),
        _ => Vec::new(),
    }
}

fn claude_user_entries(content: &Value) -> Vec<Entry> {
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let has_tool_result = items
                .iter()
                .any(|item| item.get("type").and_then(Value::as_str) == Some("tool_result"));
            if has_tool_result {
                return Vec::new();
            }
            items
                .iter()
                .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => return Vec::new(),
    };
    user_prompt_entry(&text).into_iter().collect()
}

fn claude_assistant_entries(content: &Value) -> Vec<Entry> {
    let Value::Array(items) = content else {
        return content
            .as_str()
            .and_then(assistant_text_entry)
            .into_iter()
            .collect();
    };
    let mut entries = Vec::new();
    for item in items {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => entries.extend(
                item.get("text")
                    .and_then(Value::as_str)
                    .and_then(assistant_text_entry),
            ),
            Some("tool_use") => {
                let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
                let input = item.get("input");
                let field = |key: &str| {
                    input
                        .and_then(|input| input.get(key))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                };
                if CLAUDE_EDIT_TOOLS.contains(&name) {
                    entries.extend(
                        field("file_path")
                            .or_else(|| field("notebook_path"))
                            .map(Entry::EditedFile),
                    );
                } else if name == "Bash" {
                    entries.extend(field("command").map(Entry::Command));
                }
            }
            _ => {}
        }
    }
    entries
}

fn codex_entries(value: &Value) -> Vec<Entry> {
    // Rollouts before the `{timestamp, type, payload}` envelope stored items bare.
    let (kind, payload) = match value.get("payload") {
        Some(payload) => (value.get("type").and_then(Value::as_str), payload),
        None => (Some("response_item"), value),
    };
    match kind {
        Some("response_item") => codex_response_item_entries(payload),
        Some("event_msg") => match payload.get("type").and_then(Value::as_str) {
            Some("user_message") => payload
                .get("message")
                .and_then(Value::as_str)
                .and_then(user_prompt_entry)
                .into_iter()
                .collect(),
            Some("agent_message") => payload
                .get("message")
                .and_then(Value::as_str)
                .and_then(assistant_text_entry)
                .into_iter()
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn codex_response_item_entries(payload: &Value) -> Vec<Entry> {
    match payload.get("type").and_then(Value::as_str) {
        Some("message") => {
            let text_kind = match payload.get("role").and_then(Value::as_str) {
                Some("user") => "input_text",
                Some("assistant") => "output_text",
                _ => return Vec::new(),
            };
            let text = payload
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| item.get("type").and_then(Value::as_str) == Some(text_kind))
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            match text_kind {
                "input_text" => user_prompt_entry(&text).into_iter().collect(),
                _ => assistant_text_entry(&text).into_iter().collect(),
            }
        }
        Some("function_call") => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = payload
                .get("arguments")
                .and_then(Value::as_str)
                .and_then(|arguments| serde_json::from_str::<Value>(arguments).ok())
                .unwrap_or(Value::Null);
            if name == "apply_patch" {
                return arguments
                    .get("input")
                    .and_then(Value::as_str)
                    .map(patch_entries)
                    .unwrap_or_default();
            }
            if CODEX_SHELL_TOOLS.contains(&name) {
                return codex_command_entries(arguments.get("command").or(arguments.get("cmd")));
            }
            Vec::new()
        }
        Some("custom_tool_call") => {
            if payload.get("name").and_then(Value::as_str) != Some("apply_patch") {
                return Vec::new();
            }
            payload
                .get("input")
                .and_then(Value::as_str)
                .map(patch_entries)
                .unwrap_or_default()
        }
        Some("local_shell_call") => codex_command_entries(
            payload
                .get("action")
                .and_then(|action| action.get("command")),
        ),
        _ => Vec::new(),
    }
}

fn codex_command_entries(command: Option<&Value>) -> Vec<Entry> {
    let argv: Vec<String> = match command {
        Some(Value::String(command)) => return vec![Entry::Command(command.clone())],
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => return Vec::new(),
    };
    match argv.as_slice() {
        [] => Vec::new(),
        [program, patch] if program == "apply_patch" => patch_entries(patch),
        [shell, flag, script]
            if matches!(
                shell.as_str(),
                "bash" | "zsh" | "sh" | "/bin/bash" | "/bin/zsh"
            ) && matches!(flag.as_str(), "-lc" | "-c") =>
        {
            vec![Entry::Command(script.clone())]
        }
        parts => vec![Entry::Command(
            shlex::try_join(parts.iter().map(String::as_str)).unwrap_or_else(|_| parts.join(" ")),
        )],
    }
}

fn patch_entries(patch: &str) -> Vec<Entry> {
    const FILE_HEADERS: &[&str] = &[
        "*** Update File: ",
        "*** Add File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    patch
        .lines()
        .filter_map(|line| {
            FILE_HEADERS
                .iter()
                .find_map(|header| line.strip_prefix(header))
                .map(|path| Entry::EditedFile(path.trim().to_owned()))
        })
        .collect()
}

fn user_prompt_entry(text: &str) -> Option<Entry> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || INJECTED_PROMPT_PREFIXES
            .iter()
            .any(|prefix| trimmed.starts_with(prefix))
    {
        return None;
    }
    Some(Entry::UserPrompt(trimmed.to_owned()))
}

fn assistant_text_entry(text: &str) -> Option<Entry> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| Entry::AssistantText(trimmed.to_owned()))
}

/// Keeps the first `cap` characters, marking the cut.
pub fn cap_chars(text: &str, cap: usize) -> String {
    match text.char_indices().nth(cap) {
        Some((byte_index, _)) => format!("{}… [truncated]", &text[..byte_index]),
        None => text.to_owned(),
    }
}

fn mask_secrets(text: &str) -> String {
    let mut masked = text.to_owned();
    redact_secrets_in_string(&mut masked);
    masked
}

static SECRET_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b([A-Z0-9_]*(?:TOKEN|SECRET|PASSWORD|PASSWD|API_?KEY|ACCESS_?KEY|PRIVATE_?KEY|CREDENTIALS?)[A-Z0-9_]*=)('[^']*'|\x22[^\x22]*\x22|\S+)",
    )
    .expect("valid regex")
});
static SECRET_FLAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(--?(?:token|password|passwd|secret|api-?key|access-?key|auth)(?:=|\s+))('[^']*'|\x22[^\x22]*\x22|\S+)",
    )
    .expect("valid regex")
});
static AUTH_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(authorization:\s*(?:bearer|basic|token)?\s*)[^\s'\x22]+")
        .expect("valid regex")
});

/// Masks secrets in a shell command the agent ran.
pub fn mask_command(command: &str) -> String {
    let masked = SECRET_ASSIGNMENT.replace_all(command, "${1}****");
    let masked = SECRET_FLAG.replace_all(&masked, "${1}****");
    let masked = AUTH_HEADER.replace_all(&masked, "${1}****");
    mask_secrets(&masked)
}

/// Yields a file's lines last to first, reading fixed-size chunks from the end.
pub struct ReverseLines {
    file: File,
    /// Bytes before this offset haven't been read yet.
    position: u64,
    chunk_bytes: usize,
    budget_bytes: u64,
    read_bytes: u64,
    /// The unfinished line at the front of what has been read, in file order.
    pending: VecDeque<u8>,
    pending_oversized: bool,
    ready: VecDeque<Vec<u8>>,
}

impl ReverseLines {
    pub fn new(mut file: File, chunk_bytes: usize, budget_bytes: u64) -> io::Result<Self> {
        let position = file.seek(SeekFrom::End(0))?;
        Ok(Self {
            file,
            position,
            chunk_bytes: chunk_bytes.max(1),
            budget_bytes,
            read_bytes: 0,
            pending: VecDeque::new(),
            pending_oversized: false,
            ready: VecDeque::new(),
        })
    }

    /// Whether reading stopped at the budget before the start of the file.
    pub fn stopped_early(&self) -> bool {
        self.position > 0
    }

    pub fn next_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(line) = self.ready.pop_front() {
                return Ok(Some(line));
            }
            if self.position == 0 {
                return Ok(self.take_pending());
            }
            if self.read_bytes >= self.budget_bytes {
                // The pending bytes may be the tail of a longer line; don't guess.
                return Ok(None);
            }
            self.read_chunk()?;
        }
    }

    fn read_chunk(&mut self) -> io::Result<()> {
        let length = (self.chunk_bytes as u64).min(self.position);
        self.position -= length;
        self.read_bytes += length;
        self.file.seek(SeekFrom::Start(self.position))?;
        let mut chunk = vec![0; length as usize];
        self.file.read_exact(&mut chunk)?;

        for &byte in chunk.iter().rev() {
            if byte == b'\n' {
                if let Some(line) = self.take_pending() {
                    self.ready.push_back(line);
                }
            } else if !self.pending_oversized {
                self.pending.push_front(byte);
                if self.pending.len() > MAX_LINE_BYTES {
                    self.pending.clear();
                    self.pending_oversized = true;
                }
            }
        }
        Ok(())
    }

    fn take_pending(&mut self) -> Option<Vec<u8>> {
        let oversized = std::mem::take(&mut self.pending_oversized);
        let line: Vec<u8> = self.pending.drain(..).collect();
        (!oversized && !line.is_empty()).then_some(line)
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
