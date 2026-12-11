//! API list prices used to estimate what local usage would have cost. Prices come from the
//! user-editable `~/.warp/ai-prices.json`, then from Vorssaint's bundled price list if that app is
//! installed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::parse::{Agent, CONTEXT_TIER_FLOORS, TokenCounts};

pub const VORSSAINT_PRICES_PATH: &str =
    "/Applications/Vorssaint.app/Contents/Resources/agent-prices.json";
pub const USER_PRICES_DISPLAY_PATH: &str = "~/.warp/ai-prices.json";
const PRICE_FILE_SCHEMA: u32 = 1;
const DEFAULT_WEB_SEARCH_USD: f64 = 0.01;
/// Larger price files are ignored rather than read.
const MAX_PRICE_FILE_BYTES: u64 = 4 * 1024 * 1024;

pub fn user_prices_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".warp").join("ai-prices.json"))
}

/// USD per million tokens. Missing cache rates fall back to the usual multiples of `input`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPrice {
    pub id: String,
    pub input: f64,
    pub output: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// 5-minute (Claude) or standard (Codex) cache write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
    /// 1-hour cache write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_long: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_context: Option<LongContext>,
}

/// Surcharge for requests whose prompt exceeds `above` tokens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongContext {
    pub above: u64,
    #[serde(default = "one")]
    pub input_multiplier: f64,
    #[serde(default = "one")]
    pub output_multiplier: f64,
}

fn one() -> f64 {
    1.
}

impl ModelPrice {
    fn new(id: &str, rates: [f64; 5]) -> Self {
        let [input, output, cache_read, cache_write, cache_write_long] = rates;
        Self {
            id: id.to_string(),
            input,
            output,
            cache_read: Some(cache_read),
            cache_write: Some(cache_write),
            cache_write_long: Some(cache_write_long),
            long_context: None,
        }
    }

    fn with_long_context(
        mut self,
        above: u64,
        input_multiplier: f64,
        output_multiplier: f64,
    ) -> Self {
        self.long_context = Some(LongContext {
            above,
            input_multiplier,
            output_multiplier,
        });
        self
    }

    /// Input and output multipliers for requests in `context_tier`. A surcharge applies only when
    /// the tier's floor is at or above its threshold, so thresholds between floors are skipped.
    fn multipliers(&self, context_tier: u8) -> (f64, f64) {
        let floor = CONTEXT_TIER_FLOORS
            .get(context_tier as usize)
            .copied()
            .unwrap_or_default();
        match self.long_context {
            Some(long) if floor >= long.above => (long.input_multiplier, long.output_multiplier),
            Some(_) | None => (1., 1.),
        }
    }

    fn cache_read_rate(&self) -> f64 {
        self.cache_read.unwrap_or(self.input * 0.1)
    }

    fn cache_write_rate(&self) -> f64 {
        self.cache_write.unwrap_or(self.input * 1.25)
    }

    fn cache_write_long_rate(&self) -> f64 {
        self.cache_write_long.unwrap_or(self.input * 2.)
    }

    /// Estimated USD for `tokens` sent in requests of `context_tier`.
    pub fn cost(&self, tokens: &TokenCounts, context_tier: u8, web_search_usd: f64) -> f64 {
        let (input_multiplier, output_multiplier) = self.multipliers(context_tier);
        let prompt = tokens.input as f64 * self.input
            + tokens.cache_write_5m as f64 * self.cache_write_rate()
            + tokens.cache_write_1h as f64 * self.cache_write_long_rate()
            + tokens.cache_read as f64 * self.cache_read_rate();
        let per_million =
            prompt * input_multiplier + tokens.output as f64 * self.output * output_multiplier;
        per_million / 1_000_000. + tokens.web_searches as f64 * web_search_usd
    }

    /// What the cache reads saved compared with sending the same tokens uncached.
    pub fn cache_savings(&self, tokens: &TokenCounts, context_tier: u8) -> f64 {
        let (input_multiplier, _) = self.multipliers(context_tier);
        tokens.cache_read as f64 * (self.input - self.cache_read_rate()).max(0.) * input_multiplier
            / 1_000_000.
    }
}

/// A parsed price file: `claude.models[]` and `codex.models[]` (plus `codex.tieredModels[]`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PriceList {
    pub claude: Vec<ModelPrice>,
    pub codex: Vec<ModelPrice>,
    pub web_search_usd: Option<f64>,
}

impl PriceList {
    /// Parses the price file format. Entries that do not parse are skipped so one bad row does
    /// not hide the rest.
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        let root: Value = serde_json::from_str(json)?;
        let models = |agent: &str, key: &str| -> Vec<ModelPrice> {
            root.get(agent)
                .and_then(|section| section.get(key))
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| ModelPrice::deserialize(entry).ok())
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut codex = models("codex", "models");
        codex.extend(models("codex", "tieredModels"));
        Ok(Self {
            claude: models("claude", "models"),
            codex,
            web_search_usd: root
                .get("claude")
                .and_then(|claude| claude.get("webSearch"))
                .and_then(Value::as_f64),
        })
    }

    /// Defaults written to a new user price file.
    pub fn defaults() -> Self {
        Self {
            claude: vec![
                ModelPrice::new("claude-opus-5-5", [4., 20., 0.2, 5., 8.]),
                ModelPrice::new("claude-opus-5", [5., 25., 0.5, 6.25, 10.]),
                ModelPrice::new("claude-opus-4-8", [5., 25., 0.5, 6.25, 10.]),
                ModelPrice::new("claude-sonnet-5-5", [2., 10., 0.1, 2.5, 4.]),
                ModelPrice::new("claude-haiku-5-5", [0.1, 0.5, 0.01, 0.125, 0.2])
                    .with_long_context(100_000, 5., 5.),
                ModelPrice::new("claude-fable-5-2", [8., 40., 0.2, 10., 16.]),
            ],
            codex: vec![
                ModelPrice::new("gpt-6.2-sol", [2., 10., 0.1, 2.5, 5.])
                    .with_long_context(272_000, 2., 1.5),
                ModelPrice::new("gpt-6.1-sol", [2., 10., 0.1, 2.5, 5.])
                    .with_long_context(272_000, 2., 1.5),
                ModelPrice::new("gpt-6.2-astra", [8., 40., 0.4, 10., 20.])
                    .with_long_context(272_000, 2., 1.5),
            ],
            web_search_usd: Some(DEFAULT_WEB_SEARCH_USD),
        }
    }

    pub fn to_file_json(&self, updated: &str) -> String {
        let file = serde_json::json!({
            "schema": PRICE_FILE_SCHEMA,
            "updated": updated,
            "notes": "USD per million tokens at API list prices. cacheWrite is the 5-minute \
                      (Claude) or standard (Codex) cache write; cacheWriteLong is the 1-hour write.",
            "claude": { "webSearch": self.web_search_usd, "models": self.claude },
            "codex": { "models": self.codex },
        });
        serde_json::to_string_pretty(&file).unwrap_or_default()
    }

    fn models(&self, agent: Agent) -> &[ModelPrice] {
        match agent {
            Agent::Claude => &self.claude,
            Agent::Codex => &self.codex,
        }
    }
}

/// Reads a price file, returning `None` if it is missing, too large or malformed.
pub fn read_price_file(path: &Path) -> Option<PriceList> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > MAX_PRICE_FILE_BYTES {
        log::warn!("Ignoring oversized price file {}", path.display());
        return None;
    }
    let json = std::fs::read_to_string(path).ok()?;
    match PriceList::parse(&json) {
        Ok(list) => Some(list),
        Err(err) => {
            log::warn!("Ignoring malformed price file {}: {err}", path.display());
            None
        }
    }
}

/// Price lookup in order: the user's file, then the Vorssaint fallback, then unknown.
#[derive(Clone, Debug, Default)]
pub struct PriceTable {
    sources: Vec<PriceList>,
}

impl PriceTable {
    pub fn new(user: Option<PriceList>, fallback: Option<PriceList>) -> Self {
        Self {
            sources: user.into_iter().chain(fallback).collect(),
        }
    }

    pub fn web_search_usd(&self) -> f64 {
        self.sources
            .iter()
            .find_map(|source| source.web_search_usd)
            .unwrap_or(DEFAULT_WEB_SEARCH_USD)
    }

    /// Finds the price for `model`: an exact id first, then the id without a `-YYYYMMDD` date
    /// suffix, then the longest priced id that prefixes it (e.g. a `-fast` variant's base).
    pub fn lookup(&self, agent: Agent, model: &str) -> Option<&ModelPrice> {
        let undated = strip_date_suffix(model);
        for candidate in [model, undated] {
            for source in &self.sources {
                if let Some(price) = source.models(agent).iter().find(|p| p.id == candidate) {
                    return Some(price);
                }
            }
        }
        self.sources.iter().find_map(|source| {
            source
                .models(agent)
                .iter()
                .filter(|price| {
                    undated.starts_with(&price.id)
                        && undated.as_bytes().get(price.id.len()) == Some(&b'-')
                })
                .max_by_key(|price| price.id.len())
        })
    }
}

fn strip_date_suffix(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((base, suffix)) if suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_digit()) => {
            base
        }
        _ => model,
    }
}

/// Caches lookups for one aggregation pass so each model string is resolved once.
pub struct PriceCache<'a> {
    table: &'a PriceTable,
    claude: HashMap<String, Option<&'a ModelPrice>>,
    codex: HashMap<String, Option<&'a ModelPrice>>,
}

impl<'a> PriceCache<'a> {
    pub fn new(table: &'a PriceTable) -> Self {
        Self {
            table,
            claude: HashMap::new(),
            codex: HashMap::new(),
        }
    }

    pub fn get(&mut self, agent: Agent, model: &str) -> Option<&'a ModelPrice> {
        let resolved = match agent {
            Agent::Claude => &mut self.claude,
            Agent::Codex => &mut self.codex,
        };
        if let Some(price) = resolved.get(model) {
            return *price;
        }
        let price = self.table.lookup(agent, model);
        resolved.insert(model.to_string(), price);
        price
    }

    pub fn web_search_usd(&self) -> f64 {
        self.table.web_search_usd()
    }
}

#[cfg(test)]
#[path = "pricing_tests.rs"]
mod tests;
