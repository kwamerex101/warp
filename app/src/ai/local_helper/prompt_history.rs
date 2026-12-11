//! Ghost text for agent prompts from the user's past prompts: Claude Code's
//! `~/.claude/history.jsonl` and the queries Warp keeps. Matching is instant and needs no model.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use parking_lot::Mutex;
use serde::Deserialize;

/// Only the most recent prompts are kept from Claude's history.
const MAX_CLAUDE_HISTORY_ENTRIES: usize = 5_000;
const MIN_TYPED_CHARS: usize = 3;
const MIN_ADDED_CHARS: usize = 2;
/// How Claude Code writes pasted text and images into a prompt's display text.
const PASTE_PLACEHOLDERS: [&str; 2] = ["[Pasted text #", "[Image #"];

static CLAUDE_HISTORY: LazyLock<Mutex<ClaudeHistoryCache>> = LazyLock::new(|| {
    Mutex::new(ClaudeHistoryCache::new(
        dirs::home_dir()
            .map(|home| home.join(".claude/history.jsonl"))
            .unwrap_or_default(),
    ))
});

/// A prompt the user sent before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastPrompt {
    pub text: String,
    /// The directory it was sent from.
    pub project: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub timestamp_ms: i64,
}

#[derive(Deserialize)]
struct ClaudeHistoryLine {
    display: String,
    project: Option<String>,
    timestamp: Option<i64>,
}

/// One line of `~/.claude/history.jsonl`, or `None` for a line that isn't a prompt.
pub fn parse_claude_history_line(line: &str) -> Option<PastPrompt> {
    let entry: ClaudeHistoryLine = serde_json::from_str(line).ok()?;
    Some(PastPrompt {
        text: entry.display,
        project: entry.project.filter(|project| !project.is_empty()),
        timestamp_ms: entry.timestamp.unwrap_or_default(),
    })
}

/// Claude's history, reread only when the file changes.
struct ClaudeHistoryCache {
    path: PathBuf,
    modified: Option<SystemTime>,
    prompts: Vec<PastPrompt>,
}

impl ClaudeHistoryCache {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            modified: None,
            prompts: Vec::new(),
        }
    }

    fn refresh(&mut self) {
        let modified = std::fs::metadata(&self.path)
            .and_then(|metadata| metadata.modified())
            .ok();
        if modified.is_none() || modified == self.modified {
            return;
        }
        match read_claude_history(&self.path) {
            Ok(prompts) => {
                self.prompts = prompts;
                self.modified = modified;
            }
            Err(error) => log::debug!("Could not read Claude's prompt history: {error}"),
        }
    }
}

/// The last [`MAX_CLAUDE_HISTORY_ENTRIES`] prompts in the file, read a line at a time.
fn read_claude_history(path: &Path) -> std::io::Result<Vec<PastPrompt>> {
    let mut prompts = VecDeque::with_capacity(MAX_CLAUDE_HISTORY_ENTRIES);
    for line in BufReader::new(File::open(path)?).lines() {
        let Some(prompt) = parse_claude_history_line(&line?) else {
            continue;
        };
        if prompts.len() == MAX_CLAUDE_HISTORY_ENTRIES {
            prompts.pop_front();
        }
        prompts.push_back(prompt);
    }
    Ok(prompts.into())
}

/// The ghost text for `typed` from Claude's history and `other_prompts`. Reads the history file
/// when it changed, so call it off the main thread.
pub fn suggest_from_history(
    typed: &str,
    cwd: Option<&str>,
    other_prompts: &[PastPrompt],
) -> Option<String> {
    let mut claude_history = CLAUDE_HISTORY.lock();
    claude_history.refresh();
    best_completion(
        typed,
        cwd,
        claude_history.prompts.iter().chain(other_prompts),
    )
}

/// The rest of the best past prompt that starts with `typed`: one from `cwd`'s project first,
/// then the most recent.
pub fn best_completion<'a>(
    typed: &str,
    cwd: Option<&str>,
    prompts: impl IntoIterator<Item = &'a PastPrompt>,
) -> Option<String> {
    if typed.trim().chars().count() < MIN_TYPED_CHARS {
        return None;
    }
    let allow_slash_commands = typed.starts_with('/');
    prompts
        .into_iter()
        .filter(|prompt| allow_slash_commands || !prompt.text.starts_with('/'))
        .filter(|prompt| {
            !PASTE_PLACEHOLDERS
                .iter()
                .any(|placeholder| prompt.text.contains(placeholder))
        })
        .filter_map(|prompt| {
            let rest = completion_after(&prompt.text, typed)?;
            let same_project = cwd.is_some_and(|cwd| {
                prompt
                    .project
                    .as_deref()
                    .is_some_and(|project| is_within(cwd, project))
            });
            Some(((same_project, prompt.timestamp_ms), rest))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, rest)| rest.to_owned())
}

/// The part of `candidate` after a case-insensitive `typed`, up to the end of its first line,
/// when it adds at least [`MIN_ADDED_CHARS`] characters.
pub fn completion_after<'a>(candidate: &'a str, typed: &str) -> Option<&'a str> {
    let rest = strip_prefix_ignore_case(candidate, typed)?;
    let rest = rest.lines().next().unwrap_or_default().trim_end();
    (rest.chars().count() >= MIN_ADDED_CHARS).then_some(rest)
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let mut text_chars = text.char_indices();
    for prefix_char in prefix.chars() {
        let (_, text_char) = text_chars.next()?;
        if !text_char.to_lowercase().eq(prefix_char.to_lowercase()) {
            return None;
        }
    }
    let rest_start = text_chars.next().map_or(text.len(), |(index, _)| index);
    Some(&text[rest_start..])
}

/// Whether `cwd` is `project` or inside it.
fn is_within(cwd: &str, project: &str) -> bool {
    Path::new(cwd).starts_with(project)
}

#[cfg(test)]
#[path = "prompt_history_tests.rs"]
mod tests;
