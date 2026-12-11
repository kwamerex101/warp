//! Turns single lines of Claude Code and Codex session logs into usage events. Only token counts,
//! model names, timestamps, working directories and session ids are kept; message text never
//! leaves the line buffer.

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashSet, VecDeque};
use std::hash::{Hash, Hasher};

use chrono::DateTime;
use memchr::memmem;
use serde::{Deserialize, Serialize};

/// Dedupe keys carried across incremental reads of a Claude file. Repeated lines of one response
/// are written next to each other, so a short tail is enough to catch them after a resume.
const RESUME_DEDUPE_KEYS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude",
            Agent::Codex => "Codex",
        }
    }
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Token counts for one or more requests. `input` excludes cached and cache-write tokens, and
/// `reasoning` is already included in `output`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCounts {
    #[serde(rename = "i", default, skip_serializing_if = "is_zero")]
    pub input: u64,
    #[serde(rename = "w", default, skip_serializing_if = "is_zero")]
    pub cache_write_5m: u64,
    #[serde(rename = "wl", default, skip_serializing_if = "is_zero")]
    pub cache_write_1h: u64,
    #[serde(rename = "r", default, skip_serializing_if = "is_zero")]
    pub cache_read: u64,
    #[serde(rename = "o", default, skip_serializing_if = "is_zero")]
    pub output: u64,
    #[serde(rename = "rs", default, skip_serializing_if = "is_zero")]
    pub reasoning: u64,
    #[serde(rename = "ws", default, skip_serializing_if = "is_zero")]
    pub web_searches: u64,
}

impl TokenCounts {
    pub fn add(&mut self, other: &TokenCounts) {
        self.input += other.input;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
        self.cache_read += other.cache_read;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.web_searches += other.web_searches;
    }

    pub fn cache_write(&self) -> u64 {
        self.cache_write_5m + self.cache_write_1h
    }

    /// Every prompt token, cached or not.
    pub fn total_input(&self) -> u64 {
        self.input + self.cache_write() + self.cache_read
    }

    pub fn total(&self) -> u64 {
        self.total_input() + self.output
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0 && self.web_searches == 0
    }
}

/// One deduplicated model response.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageEvent {
    /// Unix seconds.
    pub timestamp: i64,
    pub model: String,
    pub project: String,
    pub tokens: TokenCounts,
    pub context_tier: u8,
}

/// Prompt sizes at which providers switch to long-context rates. Requests are bucketed by how
/// many of these their prompt exceeds, so long-context pricing can be applied after
/// aggregation.
pub const CONTEXT_TIER_FLOORS: [u64; 4] = [0, 100_000, 200_000, 272_000];

pub fn context_tier(prompt_tokens: u64) -> u8 {
    CONTEXT_TIER_FLOORS[1..]
        .iter()
        .filter(|floor| prompt_tokens > **floor)
        .count() as u8
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RateWindow {
    pub used_percent: f64,
    pub window_minutes: Option<u64>,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodexCredits {
    #[serde(default)]
    pub has_credits: bool,
    #[serde(default)]
    pub unlimited: bool,
    pub balance: Option<String>,
}

/// Codex plan limits as reported alongside a token count.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodexLimits {
    /// Unix seconds of the log line that reported these limits.
    pub observed_at: i64,
    pub plan_type: Option<String>,
    pub primary: Option<RateWindow>,
    pub secondary: Option<RateWindow>,
    pub credits: Option<CodexCredits>,
}

/// What one log line contributed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedLine {
    pub usage: Option<UsageEvent>,
    pub limits: Option<CodexLimits>,
}

/// Parser state that must survive an incremental resume of the same file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResumeState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_keys: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

pub struct LineParser {
    agent: Agent,
    model: Option<String>,
    cwd: Option<String>,
    last_total: Option<u64>,
    session: Option<String>,
    seen: HashSet<u64>,
    recent: VecDeque<u64>,
    claude_finder: memmem::Finder<'static>,
    codex_finders: [memmem::Finder<'static>; 3],
}

impl LineParser {
    pub fn new(agent: Agent, resume: &ResumeState) -> Self {
        let recent: VecDeque<u64> = resume.recent_keys.iter().copied().collect();
        Self {
            agent,
            model: resume.model.clone(),
            cwd: resume.cwd.clone(),
            last_total: resume.last_total,
            session: resume.session.clone(),
            seen: recent.iter().copied().collect(),
            recent,
            claude_finder: memmem::Finder::new(b"\"usage\""),
            codex_finders: [
                memmem::Finder::new(b"\"token_count\""),
                memmem::Finder::new(b"\"turn_context\""),
                memmem::Finder::new(b"\"session_meta\""),
            ],
        }
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn resume_state(&self) -> ResumeState {
        ResumeState {
            recent_keys: self.recent.iter().copied().collect(),
            model: self.model.clone(),
            cwd: self.cwd.clone(),
            last_total: self.last_total,
            session: self.session.clone(),
        }
    }

    /// Parses one log line. Lines that cannot be relevant are rejected with a substring check
    /// before any JSON parsing.
    pub fn parse_line(&mut self, line: &[u8]) -> Option<ParsedLine> {
        match self.agent {
            Agent::Claude => {
                self.claude_finder.find(line)?;
                let usage = self.parse_claude(line)?;
                Some(ParsedLine {
                    usage: Some(usage),
                    limits: None,
                })
            }
            Agent::Codex => {
                if !self
                    .codex_finders
                    .iter()
                    .any(|finder| finder.find(line).is_some())
                {
                    return None;
                }
                self.parse_codex(line)
            }
        }
    }

    fn parse_claude(&mut self, line: &[u8]) -> Option<UsageEvent> {
        let line: ClaudeLine = serde_json::from_slice(line).ok()?;
        if line.kind.as_deref() != Some("assistant") {
            return None;
        }
        let message = line.message?;
        let usage = message.usage?;
        let model = message.model.as_deref().unwrap_or_default();
        if model.is_empty() || model.starts_with('<') {
            return None;
        }
        let timestamp = parse_timestamp(line.timestamp.as_deref()?)?;

        if line.request_id.is_some() || message.id.is_some() {
            let mut hasher = DefaultHasher::new();
            line.request_id.as_deref().hash(&mut hasher);
            message.id.as_deref().hash(&mut hasher);
            let key = hasher.finish();
            if !self.seen.insert(key) {
                return None;
            }
            self.recent.push_back(key);
            if self.recent.len() > RESUME_DEDUPE_KEYS {
                self.recent.pop_front();
            }
        }
        if self.session.is_none() {
            self.session = line.session_id.map(Cow::into_owned);
        }

        let cache_write = usage.cache_creation_input_tokens.unwrap_or_default();
        let (write_5m, write_1h) = match usage.cache_creation {
            Some(split) => {
                let write_1h = split.ephemeral_1h_input_tokens.unwrap_or_default();
                let write_5m = split.ephemeral_5m_input_tokens.unwrap_or_default();
                // Older lines report only the total; anything unaccounted for is a 5m write.
                let write_5m = write_5m.max(cache_write.saturating_sub(write_1h));
                (write_5m, write_1h)
            }
            None => (cache_write, 0),
        };
        let tokens = TokenCounts {
            input: usage.input_tokens.unwrap_or_default(),
            cache_write_5m: write_5m,
            cache_write_1h: write_1h,
            cache_read: usage.cache_read_input_tokens.unwrap_or_default(),
            output: usage.output_tokens.unwrap_or_default(),
            reasoning: usage
                .output_tokens_details
                .and_then(|details| details.thinking_tokens)
                .unwrap_or_default(),
            web_searches: usage
                .server_tool_use
                .and_then(|tools| tools.web_search_requests)
                .unwrap_or_default(),
        };
        if tokens.is_empty() {
            return None;
        }
        Some(UsageEvent {
            timestamp,
            model: canonical_claude_model(model),
            project: line.cwd.map(Cow::into_owned).unwrap_or_default(),
            context_tier: context_tier(tokens.total_input()),
            tokens,
        })
    }

    fn parse_codex(&mut self, line: &[u8]) -> Option<ParsedLine> {
        let line: CodexLine = serde_json::from_slice(line).ok()?;
        let payload = line.payload?;
        match (line.kind.as_deref(), payload.kind.as_deref()) {
            (Some("session_meta"), _) => {
                if let Some(id) = payload.id {
                    self.session = Some(id.into_owned());
                }
                if let Some(cwd) = payload.cwd {
                    self.cwd = Some(cwd.into_owned());
                }
                None
            }
            (Some("turn_context"), _) => {
                if let Some(model) = payload.model.filter(|model| !model.is_empty()) {
                    self.model = Some(model.into_owned());
                }
                if let Some(cwd) = payload.cwd {
                    self.cwd = Some(cwd.into_owned());
                }
                None
            }
            (_, Some("token_count")) => {
                let timestamp = parse_timestamp(line.timestamp.as_deref()?)?;
                let parsed = ParsedLine {
                    usage: self.codex_usage(timestamp, payload.info),
                    limits: payload
                        .rate_limits
                        .map(|limits| limits.into_limits(timestamp)),
                };
                (parsed != ParsedLine::default()).then_some(parsed)
            }
            _ => None,
        }
    }

    fn codex_usage(&mut self, timestamp: i64, info: Option<CodexInfo>) -> Option<UsageEvent> {
        let info = info?;
        let last = info.last_token_usage?;
        // Codex repeats a token count when only the limits changed; the running total is the
        // tell.
        if let Some(total) = info.total_token_usage.and_then(|total| total.total_tokens) {
            if self.last_total == Some(total) {
                return None;
            }
            self.last_total = Some(total);
        }
        let input = last.input_tokens.unwrap_or_default();
        let cached = last.cached_input_tokens.unwrap_or_default();
        let cache_write = last.cache_write_input_tokens.unwrap_or_default();
        let output = last.output_tokens.unwrap_or_default();
        let tokens = TokenCounts {
            input: input.saturating_sub(cached).saturating_sub(cache_write),
            cache_write_5m: cache_write,
            cache_write_1h: 0,
            cache_read: cached,
            output,
            reasoning: last.reasoning_output_tokens.unwrap_or_default().min(output),
            web_searches: 0,
        };
        if tokens.is_empty() {
            return None;
        }
        Some(UsageEvent {
            timestamp,
            model: self.model.clone().unwrap_or_else(|| "unknown".to_string()),
            project: self.cwd.clone().unwrap_or_default(),
            context_tier: context_tier(input),
            tokens,
        })
    }
}

/// Maps Claude Code's family aliases to the current model of that family.
pub fn canonical_claude_model(model: &str) -> String {
    match model {
        "opus" => "claude-opus-5-5",
        "sonnet" => "claude-sonnet-5-5",
        "haiku" => "claude-haiku-5-5",
        "fable" => "claude-fable-5-2",
        other => other,
    }
    .to_string()
}

fn parse_timestamp(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp())
}

#[derive(Deserialize)]
struct ClaudeLine<'a> {
    #[serde(rename = "type", borrow, default)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    cwd: Option<Cow<'a, str>>,
    #[serde(rename = "sessionId", borrow, default)]
    session_id: Option<Cow<'a, str>>,
    #[serde(rename = "requestId", borrow, default)]
    request_id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    message: Option<ClaudeMessage<'a>>,
}

#[derive(Deserialize)]
struct ClaudeMessage<'a> {
    #[serde(borrow, default)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    model: Option<Cow<'a, str>>,
    #[serde(default)]
    usage: Option<ClaudeUsage>,
}

#[derive(Deserialize)]
struct ClaudeUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_creation: Option<ClaudeCacheCreation>,
    #[serde(default)]
    server_tool_use: Option<ClaudeServerToolUse>,
    #[serde(default)]
    output_tokens_details: Option<ClaudeOutputDetails>,
}

#[derive(Deserialize)]
struct ClaudeCacheCreation {
    #[serde(default)]
    ephemeral_5m_input_tokens: Option<u64>,
    #[serde(default)]
    ephemeral_1h_input_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct ClaudeServerToolUse {
    #[serde(default)]
    web_search_requests: Option<u64>,
}

#[derive(Deserialize)]
struct ClaudeOutputDetails {
    #[serde(default)]
    thinking_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct CodexLine<'a> {
    #[serde(rename = "type", borrow, default)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    payload: Option<CodexPayload<'a>>,
}

#[derive(Deserialize)]
struct CodexPayload<'a> {
    #[serde(rename = "type", borrow, default)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    cwd: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    model: Option<Cow<'a, str>>,
    #[serde(default)]
    info: Option<CodexInfo>,
    #[serde(default)]
    rate_limits: Option<CodexRateLimits>,
}

#[derive(Deserialize)]
struct CodexInfo {
    #[serde(default)]
    total_token_usage: Option<CodexUsage>,
    #[serde(default)]
    last_token_usage: Option<CodexUsage>,
}

#[derive(Deserialize)]
struct CodexUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    cached_input_tokens: Option<u64>,
    #[serde(default)]
    cache_write_input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    reasoning_output_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct CodexRateLimits {
    #[serde(default)]
    plan_type: Option<String>,
    #[serde(default)]
    primary: Option<RateWindow>,
    #[serde(default)]
    secondary: Option<RateWindow>,
    #[serde(default)]
    credits: Option<CodexCredits>,
}

impl CodexRateLimits {
    fn into_limits(self, observed_at: i64) -> CodexLimits {
        CodexLimits {
            observed_at,
            plan_type: self.plan_type,
            primary: self.primary,
            secondary: self.secondary,
            credits: self.credits,
        }
    }
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
