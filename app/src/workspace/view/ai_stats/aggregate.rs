//! Turns the usage index into the numbers each panel card shows. Pure over its inputs so the
//! range, bucketing and streak rules can be tested with a fixed clock and time zone.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, TimeZone, Timelike};

use super::indexer::{UsageIndex, WINDOW_DAYS};
use super::parse::{Agent, CodexLimits, TokenCounts};
use super::pricing::{PriceCache, PriceTable};

const TOP_ROWS: usize = 6;
const RECENT_SESSIONS: usize = 8;
/// A session with a usage line this recent counts as running.
pub const LIVE_WINDOW_SECONDS: i64 = 120;
pub const HEATMAP_WEEKS: usize = 13;
const SECONDS_PER_HOUR: i64 = 3600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Range {
    #[default]
    Today,
    Week,
    Month,
    Quarter,
}

impl Range {
    pub const ALL: [Range; 4] = [Range::Today, Range::Week, Range::Month, Range::Quarter];

    pub fn label(self) -> &'static str {
        match self {
            Range::Today => "Today",
            Range::Week => "7d",
            Range::Month => "30d",
            Range::Quarter => "13w",
        }
    }

    /// Local calendar days covered, ending today.
    pub fn days(self) -> i64 {
        match self {
            Range::Today => 1,
            Range::Week => 7,
            Range::Month => 30,
            Range::Quarter => WINDOW_DAYS,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PerAgent<T> {
    pub claude: T,
    pub codex: T,
}

impl<T: Copy + std::ops::Add<Output = T>> PerAgent<T> {
    fn get_mut(&mut self, agent: Agent) -> &mut T {
        match agent {
            Agent::Claude => &mut self.claude,
            Agent::Codex => &mut self.codex,
        }
    }

    pub fn total(&self) -> T {
        self.claude + self.codex
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrendBar {
    /// Local start of the hour or day.
    pub start: NaiveDateTime,
    pub cost: PerAgent<f64>,
    pub tokens: PerAgent<u64>,
    pub is_current: bool,
}

/// A row of the Models or Projects card.
#[derive(Clone, Debug, PartialEq)]
pub struct RankedRow {
    pub label: String,
    /// Full model id or project path, shown on hover.
    pub detail: String,
    /// The agent that spent the most on this row, for its colour.
    pub agent: Agent,
    /// `None` when none of the row's tokens have a known price.
    pub cost: Option<f64>,
    pub tokens: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeatCell {
    pub date: NaiveDate,
    pub cost: f64,
    pub tokens: u64,
    /// 0 (no activity) to 4.
    pub level: u8,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActivityStats {
    pub current_streak: u32,
    pub active_days: u32,
    pub busiest_day: Option<(NaiveDate, f64)>,
    pub average_per_active_day: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub agent: Agent,
    pub project: String,
    pub model: String,
    /// Unix seconds.
    pub start: i64,
    pub end: i64,
    pub cost: Option<f64>,
    pub output_tokens: u64,
    pub tokens: u64,
}

impl SessionSummary {
    pub fn duration_seconds(&self) -> i64 {
        (self.end - self.start).max(0)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub range: Range,
    pub cost: PerAgent<f64>,
    pub tokens: TokenCounts,
    pub tokens_by_agent: PerAgent<u64>,
    pub saved_by_cache: f64,
    pub unpriced_models: Vec<String>,
    /// Hourly for [`Range::Today`], otherwise daily.
    pub trend: Vec<TrendBar>,
    pub models: Vec<RankedRow>,
    pub projects: Vec<RankedRow>,
    /// Week columns, each with Monday-first day rows. Days after today are `None`.
    pub heatmap: Vec<[Option<HeatCell>; 7]>,
    pub activity: ActivityStats,
    pub sessions_in_range: usize,
    pub longest_session: Option<SessionSummary>,
    pub recent_sessions: Vec<SessionSummary>,
    pub live_sessions: Vec<SessionSummary>,
    pub last_session: Option<SessionSummary>,
    pub codex_limits: Option<CodexLimits>,
    pub has_data: bool,
}

impl Stats {
    pub fn total_cost(&self) -> f64 {
        self.cost.total()
    }

    pub fn average_per_session(&self) -> Option<f64> {
        (self.sessions_in_range > 0).then(|| self.total_cost() / self.sessions_in_range as f64)
    }

    /// Share of prompt tokens served from the cache, 0 to 1.
    pub fn cache_share(&self) -> f64 {
        let input = self.tokens.total_input();
        if input == 0 {
            return 0.;
        }
        self.tokens.cache_read as f64 / input as f64
    }

    pub fn output_input_ratio(&self) -> Option<f64> {
        let input = self.tokens.total_input();
        (input > 0).then(|| self.tokens.output as f64 / input as f64)
    }
}

#[derive(Default)]
struct RowAcc {
    cost: PerAgent<f64>,
    priced: bool,
    tokens: u64,
}

#[derive(Default)]
struct DayAcc {
    cost: PerAgent<f64>,
    tokens: PerAgent<u64>,
}

struct SessionAcc {
    agent: Agent,
    start: i64,
    end: i64,
    cost: f64,
    priced: bool,
    output: u64,
    tokens: u64,
    in_range: bool,
    model_tokens: HashMap<String, u64>,
    /// Project of the most recent bucket.
    project: (i64, String),
}

/// Converts unix hours to local time, caching each hour once.
struct LocalHours<'a, Tz: TimeZone> {
    tz: &'a Tz,
    cache: HashMap<i64, NaiveDateTime>,
}

impl<Tz: TimeZone> LocalHours<'_, Tz> {
    fn get(&mut self, hour: i64) -> Option<NaiveDateTime> {
        if let Some(local) = self.cache.get(&hour) {
            return Some(*local);
        }
        let local = self
            .tz
            .timestamp_opt(hour * SECONDS_PER_HOUR, 0)
            .earliest()?
            .naive_local();
        self.cache.insert(hour, local);
        Some(local)
    }
}

pub fn compute<Tz: TimeZone>(
    index: &UsageIndex,
    prices: &PriceTable,
    now: &DateTime<Tz>,
    range: Range,
) -> Stats {
    let tz = now.timezone();
    let now_ts = now.timestamp();
    let today = now.date_naive();
    let range_start = today - Duration::days(range.days() - 1);
    let mut hours = LocalHours {
        tz: &tz,
        cache: HashMap::new(),
    };
    let mut price_cache = PriceCache::new(prices);
    let web_search_usd = price_cache.web_search_usd();

    let mut stats = Stats {
        range,
        has_data: !index.files.is_empty(),
        codex_limits: index.latest_codex_limits().cloned(),
        ..Default::default()
    };
    let mut days: HashMap<NaiveDate, DayAcc> = HashMap::new();
    let mut hourly: HashMap<u32, DayAcc> = HashMap::new();
    let mut models: HashMap<(Agent, String), RowAcc> = HashMap::new();
    let mut projects: HashMap<String, RowAcc> = HashMap::new();
    let mut sessions: HashMap<(Agent, String), SessionAcc> = HashMap::new();
    let mut unpriced: HashSet<String> = HashSet::new();

    for file in index.files.values() {
        let agent = file.agent;
        let session = sessions
            .entry((agent, file.session.clone()))
            .or_insert_with(|| SessionAcc {
                agent,
                start: i64::MAX,
                end: i64::MIN,
                cost: 0.,
                priced: false,
                output: 0,
                tokens: 0,
                in_range: false,
                model_tokens: HashMap::new(),
                project: (i64::MIN, String::new()),
            });
        if let (Some(first), Some(last)) = (file.first_ts, file.last_ts) {
            session.start = session.start.min(first);
            session.end = session.end.max(last);
        }

        for bucket in &file.buckets {
            let Some(local) = hours.get(bucket.hour) else {
                continue;
            };
            let date = local.date();
            let price = price_cache.get(agent, &bucket.model);
            let cost =
                price.map(|price| price.cost(&bucket.tokens, bucket.context_tier, web_search_usd));
            let tokens = bucket.tokens.total();
            if price.is_none() {
                unpriced.insert(bucket.model.clone());
            }

            session.cost += cost.unwrap_or_default();
            session.priced |= cost.is_some();
            session.output += bucket.tokens.output;
            session.tokens += tokens;
            *session
                .model_tokens
                .entry(bucket.model.clone())
                .or_default() += tokens;
            if bucket.hour >= session.project.0 {
                session.project = (bucket.hour, bucket.project.clone());
            }

            let day = days.entry(date).or_default();
            *day.cost.get_mut(agent) += cost.unwrap_or_default();
            *day.tokens.get_mut(agent) += tokens;

            if date < range_start || date > today {
                continue;
            }
            session.in_range = true;
            *stats.cost.get_mut(agent) += cost.unwrap_or_default();
            *stats.tokens_by_agent.get_mut(agent) += tokens;
            stats.tokens.add(&bucket.tokens);
            stats.saved_by_cache += price.map_or(0., |price| {
                price.cache_savings(&bucket.tokens, bucket.context_tier)
            });

            if range == Range::Today {
                let hour = hourly.entry(local.hour()).or_default();
                *hour.cost.get_mut(agent) += cost.unwrap_or_default();
                *hour.tokens.get_mut(agent) += tokens;
            }
            let model = models.entry((agent, bucket.model.clone())).or_default();
            *model.cost.get_mut(agent) += cost.unwrap_or_default();
            model.priced |= cost.is_some();
            model.tokens += tokens;
            let project = projects.entry(bucket.project.clone()).or_default();
            *project.cost.get_mut(agent) += cost.unwrap_or_default();
            project.priced |= cost.is_some();
            project.tokens += tokens;
        }
    }

    stats.unpriced_models = unpriced.into_iter().collect();
    stats.unpriced_models.sort();
    stats.trend = trend(range, now, &days, &hourly);
    stats.models = top_rows(
        models
            .into_iter()
            .map(|((agent, model), acc)| (model.clone(), model, Some(agent), acc)),
    );
    stats.projects = top_rows(
        projects
            .into_iter()
            .map(|(path, acc)| (project_name(&path), path, None, acc)),
    );
    stats.heatmap = heatmap(today, &days);
    stats.activity = activity(today, range_start, &days);

    let summaries: Vec<(bool, SessionSummary)> = sessions
        .into_iter()
        .filter(|(_, acc)| acc.tokens > 0 && acc.start <= acc.end)
        .map(|((_, id), acc)| (acc.in_range, summarize(id, acc)))
        .collect();
    stats.live_sessions = summaries
        .iter()
        .filter(|(_, session)| now_ts - session.end <= LIVE_WINDOW_SECONDS)
        .map(|(_, session)| session.clone())
        .collect();
    stats
        .live_sessions
        .sort_by_key(|session| std::cmp::Reverse(session.end));
    stats.last_session = summaries
        .iter()
        .map(|(_, session)| session)
        .max_by_key(|session| session.end)
        .cloned();
    let mut in_range: Vec<SessionSummary> = summaries
        .into_iter()
        .filter_map(|(in_range, session)| in_range.then_some(session))
        .collect();
    stats.sessions_in_range = in_range.len();
    stats.longest_session = in_range
        .iter()
        .max_by_key(|session| session.duration_seconds())
        .cloned();
    in_range.sort_by_key(|session| std::cmp::Reverse(session.end));
    in_range.truncate(RECENT_SESSIONS);
    stats.recent_sessions = in_range;
    stats
}

fn summarize(id: String, acc: SessionAcc) -> SessionSummary {
    let model = acc
        .model_tokens
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(model, _)| model)
        .unwrap_or_default();
    SessionSummary {
        id,
        agent: acc.agent,
        project: acc.project.1,
        model,
        start: acc.start,
        end: acc.end,
        cost: acc.priced.then_some(acc.cost),
        output_tokens: acc.output,
        tokens: acc.tokens,
    }
}

/// The last path component of a working directory.
pub fn project_name(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ if path.is_empty() => "Unknown".to_string(),
        _ => path.to_string(),
    }
}

fn top_rows(rows: impl Iterator<Item = (String, String, Option<Agent>, RowAcc)>) -> Vec<RankedRow> {
    let mut rows: Vec<RankedRow> = rows
        .map(|(label, detail, agent, acc)| RankedRow {
            label,
            detail,
            agent: agent.unwrap_or(if acc.cost.codex > acc.cost.claude {
                Agent::Codex
            } else {
                Agent::Claude
            }),
            cost: acc.priced.then(|| acc.cost.total()),
            tokens: acc.tokens,
        })
        .collect();
    rows.sort_by(|a, b| {
        b.cost
            .unwrap_or_default()
            .total_cmp(&a.cost.unwrap_or_default())
            .then_with(|| b.tokens.cmp(&a.tokens))
            .then_with(|| a.label.cmp(&b.label))
    });
    rows.truncate(TOP_ROWS);
    rows
}

fn trend<Tz: TimeZone>(
    range: Range,
    now: &DateTime<Tz>,
    days: &HashMap<NaiveDate, DayAcc>,
    hourly: &HashMap<u32, DayAcc>,
) -> Vec<TrendBar> {
    let today = now.date_naive();
    match range {
        Range::Today => (0..24)
            .map(|hour| {
                let acc = hourly.get(&hour);
                TrendBar {
                    start: today.and_hms_opt(hour, 0, 0).unwrap_or_default(),
                    cost: acc.map(|acc| acc.cost).unwrap_or_default(),
                    tokens: acc.map(|acc| acc.tokens).unwrap_or_default(),
                    is_current: hour == now.hour(),
                }
            })
            .collect(),
        Range::Week | Range::Month | Range::Quarter => (0..range.days())
            .rev()
            .map(|days_ago| {
                let date = today - Duration::days(days_ago);
                let acc = days.get(&date);
                TrendBar {
                    start: date.and_hms_opt(0, 0, 0).unwrap_or_default(),
                    cost: acc.map(|acc| acc.cost).unwrap_or_default(),
                    tokens: acc.map(|acc| acc.tokens).unwrap_or_default(),
                    is_current: days_ago == 0,
                }
            })
            .collect(),
    }
}

fn is_active(day: Option<&DayAcc>) -> bool {
    day.is_some_and(|day| day.tokens.total() > 0)
}

/// Consecutive active days ending today, or ending yesterday if today has no usage yet.
pub fn current_streak(today: NaiveDate, is_active_on: impl Fn(NaiveDate) -> bool) -> u32 {
    let mut date = if is_active_on(today) {
        today
    } else {
        today - Duration::days(1)
    };
    let mut streak = 0;
    while is_active_on(date) {
        streak += 1;
        date -= Duration::days(1);
    }
    streak
}

fn activity(
    today: NaiveDate,
    range_start: NaiveDate,
    days: &HashMap<NaiveDate, DayAcc>,
) -> ActivityStats {
    let mut stats = ActivityStats {
        current_streak: current_streak(today, |date| is_active(days.get(&date))),
        ..Default::default()
    };
    let mut total = 0.;
    for (date, day) in days {
        if *date < range_start || *date > today || !is_active(Some(day)) {
            continue;
        }
        stats.active_days += 1;
        let cost = day.cost.total();
        total += cost;
        if stats.busiest_day.is_none_or(|(busiest, busiest_cost)| {
            cost > busiest_cost || (cost == busiest_cost && *date > busiest)
        }) {
            stats.busiest_day = Some((*date, cost));
        }
    }
    if stats.active_days > 0 {
        stats.average_per_active_day = total / stats.active_days as f64;
    }
    stats
}

/// Intensity 1 to 4 relative to the busiest day, or 0 for no usage.
pub fn heat_level(cost: f64, tokens: u64, max_cost: f64) -> u8 {
    if tokens == 0 && cost <= 0. {
        return 0;
    }
    if max_cost <= 0. {
        return 1;
    }
    ((cost / max_cost * 4.).ceil() as u8).clamp(1, 4)
}

fn heatmap(today: NaiveDate, days: &HashMap<NaiveDate, DayAcc>) -> Vec<[Option<HeatCell>; 7]> {
    let this_monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
    let first_monday = this_monday - Duration::weeks(HEATMAP_WEEKS as i64 - 1);
    let max_cost = days
        .iter()
        .filter(|(date, _)| **date >= first_monday && **date <= today)
        .map(|(_, day)| day.cost.total())
        .fold(0., f64::max);
    (0..HEATMAP_WEEKS)
        .map(|week| {
            std::array::from_fn(|weekday| {
                let date = first_monday + Duration::days((week * 7 + weekday) as i64);
                if date > today {
                    return None;
                }
                let day = days.get(&date);
                let cost = day.map(|day| day.cost.total()).unwrap_or_default();
                let tokens = day.map(|day| day.tokens.total()).unwrap_or_default();
                Some(HeatCell {
                    date,
                    cost,
                    tokens,
                    level: heat_level(cost, tokens, max_cost),
                })
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "aggregate_tests.rs"]
mod tests;
