//! Claude plan limits, read from the usage cache Claude Code keeps in `~/.claude.json`. Only the
//! `cachedUsageUtilization` entry is deserialized; every other key in that file is skipped.

use std::path::{Path, PathBuf};

use chrono::DateTime;
use serde::Deserialize;

/// Claude Code's config file is normally a few hundred KB; anything far larger is not read.
const MAX_CONFIG_BYTES: u64 = 32 * 1024 * 1024;

pub fn claude_config_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".claude.json"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct LimitWindow {
    pub used_percent: f64,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeLimits {
    /// Unix seconds when Claude Code fetched these numbers.
    pub fetched_at: i64,
    pub session: Option<LimitWindow>,
    pub weekly: Option<LimitWindow>,
}

pub fn read_claude_limits(path: &Path) -> Option<ClaudeLimits> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > MAX_CONFIG_BYTES {
        return None;
    }
    let json = std::fs::read(path).ok()?;
    parse_claude_limits(&json)
}

pub fn parse_claude_limits(json: &[u8]) -> Option<ClaudeLimits> {
    let config: ClaudeConfig = serde_json::from_slice(json).ok()?;
    let cached = config.cached_usage?;
    let utilization = cached.utilization?;
    let limits = ClaudeLimits {
        fetched_at: cached.fetched_at_ms? / 1000,
        session: utilization.five_hour.and_then(UsageWindow::into_window),
        weekly: utilization.seven_day.and_then(UsageWindow::into_window),
    };
    (limits.session.is_some() || limits.weekly.is_some()).then_some(limits)
}

#[derive(Deserialize)]
struct ClaudeConfig {
    #[serde(rename = "cachedUsageUtilization", default)]
    cached_usage: Option<CachedUsage>,
}

#[derive(Deserialize)]
struct CachedUsage {
    #[serde(rename = "fetchedAtMs", default)]
    fetched_at_ms: Option<i64>,
    #[serde(default)]
    utilization: Option<Utilization>,
}

#[derive(Deserialize)]
struct Utilization {
    #[serde(default)]
    five_hour: Option<UsageWindow>,
    #[serde(default)]
    seven_day: Option<UsageWindow>,
}

#[derive(Deserialize)]
struct UsageWindow {
    #[serde(default)]
    utilization: Option<f64>,
    #[serde(default)]
    utilization_precise: Option<f64>,
    #[serde(default)]
    resets_at: Option<String>,
}

impl UsageWindow {
    fn into_window(self) -> Option<LimitWindow> {
        Some(LimitWindow {
            used_percent: self.utilization_precise.or(self.utilization)?,
            resets_at: self
                .resets_at
                .and_then(|value| DateTime::parse_from_rfc3339(&value).ok())
                .map(|time| time.timestamp()),
        })
    }
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
