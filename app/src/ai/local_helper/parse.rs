//! Strict parsing of the local AI helper's answers. Anything that doesn't match the requested
//! shape is rejected rather than guessed at.

use serde::Deserialize;

use super::prompt_history::completion_after;

const MAX_COMMAND_LEN: usize = 500;
const MAX_SUGGESTIONS: usize = 3;
const MAX_TITLE_LEN: usize = 120;
const MAX_COMPLETION_WORDS: usize = 15;

/// One command from AI command search.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CommandSuggestion {
    pub command: String,
    pub description: String,
}

/// The single command line in `output`, or `None` when there isn't exactly one.
pub fn single_command_line(output: &str) -> Option<String> {
    let mut lines = strip_code_fences(output)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let command = unwrap_quotes(line.strip_prefix("$ ").unwrap_or(line)).trim();
    is_valid_command(command).then(|| command.to_owned())
}

/// Up to three suggestions from a JSON array of `{"command", "description"}` objects. Entries
/// whose command isn't a single line are dropped; an answer with none left is an error.
pub fn parse_command_suggestions(output: &str) -> anyhow::Result<Vec<CommandSuggestion>> {
    let suggestions: Vec<CommandSuggestion> = serde_json::from_str(strip_code_fences(output))?;
    let suggestions: Vec<CommandSuggestion> = suggestions
        .into_iter()
        .filter_map(|suggestion| {
            let command = suggestion.command.trim();
            if !is_valid_command(command) {
                return None;
            }
            Some(CommandSuggestion {
                command: command.to_owned(),
                description: suggestion
                    .description
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            })
        })
        .take(MAX_SUGGESTIONS)
        .collect();
    anyhow::ensure!(!suggestions.is_empty(), "no usable command suggestions");
    Ok(suggestions)
}

/// The ghost text for a prompt completion: what the one-line answer adds after `typed`, which
/// it must start with (ignoring case), when that is at most [`MAX_COMPLETION_WORDS`] words.
pub fn prompt_completion(output: &str, typed: &str) -> Option<String> {
    let mut lines = strip_code_fences(output)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let line = unwrap_quotes(lines.next()?);
    if lines.next().is_some() {
        return None;
    }
    let rest = completion_after(line, typed)?;
    (rest.split_whitespace().count() <= MAX_COMPLETION_WORDS).then(|| rest.to_owned())
}

/// A free-text answer such as a commit message or PR description, without a wrapping fence.
pub fn text_answer(output: &str) -> Option<String> {
    let text = strip_code_fences(output);
    (!text.is_empty()).then(|| text.to_owned())
}

pub fn pr_title(output: &str) -> Option<String> {
    let title = strip_code_fences(output).lines().next()?.trim();
    let title = unwrap_quotes(title.trim_start_matches('#').trim()).trim();
    (!title.is_empty() && title.len() <= MAX_TITLE_LEN).then(|| title.to_owned())
}

/// `text` without a surrounding Markdown code fence (and its language tag), trimmed.
fn strip_code_fences(text: &str) -> &str {
    let text = text.trim();
    let Some(rest) = text.strip_prefix("```") else {
        return text;
    };
    let body = rest.split_once('\n').map_or("", |(_language, body)| body);
    body.trim_end().strip_suffix("```").unwrap_or(body).trim()
}

/// `text` without one pair of wrapping backticks or quotes, when they wrap the whole of it.
fn unwrap_quotes(text: &str) -> &str {
    for quote in ['`', '"', '\''] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
            && !inner.contains(quote)
        {
            return inner;
        }
    }
    text
}

fn is_valid_command(command: &str) -> bool {
    !command.is_empty()
        && command.len() <= MAX_COMMAND_LEN
        && !command.contains('\n')
        && !command.starts_with('{')
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
