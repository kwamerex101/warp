use std::sync::Arc;

use chrono::{FixedOffset, NaiveDate, TimeZone};

use super::super::indexer::{Bucket, FileIndex};
use super::super::parse::ResumeState;
use super::super::pricing::PriceList;
use super::*;

/// UTC+05:00, so a UTC evening is the next local morning.
fn tz() -> FixedOffset {
    FixedOffset::east_opt(5 * 3600).unwrap()
}

fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<FixedOffset> {
    tz().with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
}

fn tokens(output: u64) -> TokenCounts {
    TokenCounts {
        input: 1_000_000,
        output,
        ..Default::default()
    }
}

fn bucket(at: &DateTime<FixedOffset>, model: &str, project: &str, output: u64) -> Bucket {
    Bucket {
        hour: at.timestamp().div_euclid(3600),
        model: model.to_string(),
        project: project.to_string(),
        context_tier: 0,
        tokens: tokens(output),
    }
}

fn file(agent: Agent, session: &str, buckets: Vec<Bucket>) -> FileIndex {
    let first = buckets.iter().map(|b| b.hour * 3600).min();
    let last = buckets.iter().map(|b| b.hour * 3600 + 1800).max();
    FileIndex {
        agent,
        inode: 1,
        size: 0,
        mtime: 0,
        offset: 0,
        session: session.to_string(),
        first_ts: first,
        last_ts: last,
        buckets,
        limits: None,
        resume: ResumeState::default(),
    }
}

fn index(files: Vec<FileIndex>) -> UsageIndex {
    let mut index = UsageIndex::new();
    for (position, file) in files.into_iter().enumerate() {
        index
            .files
            .insert(format!("/logs/{position}.jsonl"), Arc::new(file));
    }
    index
}

fn prices() -> PriceTable {
    PriceTable::new(Some(PriceList::defaults()), None)
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn buckets_follow_local_hours_and_days() {
    let now = local(2026, 12, 11, 9, 0);
    // 20:30 UTC on Dec 10 is 01:30 local on Dec 11.
    let late = tz().from_utc_datetime(
        &NaiveDate::from_ymd_opt(2026, 12, 10)
            .unwrap()
            .and_hms_opt(20, 30, 0)
            .unwrap(),
    );
    let yesterday = local(2026, 12, 10, 23, 0);
    let index = index(vec![file(
        Agent::Codex,
        "s1",
        vec![
            bucket(&late, "gpt-6.2-sol", "/work/app", 0),
            bucket(&yesterday, "gpt-6.2-sol", "/work/app", 0),
        ],
    )]);

    let today = compute(&index, &prices(), &now, Range::Today);
    assert_eq!(today.trend.len(), 24);
    assert_close(today.trend[1].cost.codex, 2.);
    assert_close(today.total_cost(), 2.);
    assert!(today.trend[9].is_current);

    let week = compute(&index, &prices(), &now, Range::Week);
    assert_eq!(week.trend.len(), 7);
    assert_close(week.trend[6].cost.codex, 2.);
    assert_close(week.trend[5].cost.codex, 2.);
    assert!(week.trend[6].is_current);
    assert_eq!(week.trend[6].start.date(), now.date_naive());
}

#[test]
fn ranges_aggregate_totals_models_and_projects() {
    let now = local(2026, 12, 11, 12, 0);
    let index = index(vec![
        file(
            Agent::Claude,
            "c1",
            vec![
                bucket(
                    &local(2026, 12, 11, 10, 0),
                    "claude-opus-5-5",
                    "/work/app",
                    1_000_000,
                ),
                bucket(
                    &local(2026, 12, 3, 10, 0),
                    "claude-opus-5-5",
                    "/work/old/",
                    0,
                ),
            ],
        ),
        file(
            Agent::Codex,
            "x1",
            vec![bucket(
                &local(2026, 12, 11, 11, 0),
                "gpt-mystery",
                "/work/app",
                0,
            )],
        ),
    ]);

    let today = compute(&index, &prices(), &now, Range::Today);
    // Opus: 1M input at $4 plus 1M output at $20; the Codex model has no price.
    assert_close(today.cost.claude, 24.);
    assert_close(today.cost.codex, 0.);
    assert_eq!(today.unpriced_models, ["gpt-mystery"]);
    assert_eq!(today.tokens_by_agent.codex, 1_000_000);
    assert_eq!(today.models[0].label, "claude-opus-5-5");
    assert_eq!(today.models[1].cost, None);
    assert_eq!(today.projects.len(), 1);
    assert_eq!(today.projects[0].label, "app");
    assert_eq!(today.projects[0].detail, "/work/app");
    assert_eq!(today.sessions_in_range, 2);

    let month = compute(&index, &prices(), &now, Range::Month);
    assert_close(month.cost.claude, 28.);
    let labels: Vec<&str> = month
        .projects
        .iter()
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(labels, ["app", "old"]);
}

#[test]
fn sessions_report_live_recent_and_longest() {
    let now = local(2026, 12, 11, 12, 0);
    let mut live = file(
        Agent::Claude,
        "live",
        vec![bucket(
            &local(2026, 12, 11, 11, 0),
            "claude-opus-5-5",
            "/work/app",
            10,
        )],
    );
    live.first_ts = Some(now.timestamp() - 3600);
    live.last_ts = Some(now.timestamp() - 30);
    let mut old = file(
        Agent::Codex,
        "old",
        vec![bucket(
            &local(2026, 12, 11, 8, 0),
            "gpt-6.2-sol",
            "/work/lib",
            10,
        )],
    );
    old.first_ts = Some(now.timestamp() - 5 * 3600);
    old.last_ts = Some(now.timestamp() - 2 * 3600);
    let index = index(vec![live, old]);

    let stats = compute(&index, &prices(), &now, Range::Today);
    let live_ids: Vec<&str> = stats.live_sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(live_ids, ["live"]);
    let recent: Vec<&str> = stats
        .recent_sessions
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(recent, ["live", "old"]);
    assert_eq!(stats.longest_session.as_ref().unwrap().id, "old");
    assert_eq!(stats.last_session.as_ref().unwrap().id, "live");
    assert_eq!(stats.live_sessions[0].project, "/work/app");
}

#[test]
fn streak_counts_back_from_today_or_yesterday() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
    let days = |offsets: &'static [i64]| {
        move |date: NaiveDate| offsets.contains(&(today - date).num_days())
    };
    assert_eq!(current_streak(today, days(&[0, 1, 2, 4])), 3);
    assert_eq!(
        current_streak(today, days(&[1, 2])),
        2,
        "today may not have started"
    );
    assert_eq!(current_streak(today, days(&[2, 3])), 0);
    assert_eq!(current_streak(today, days(&[])), 0);
}

#[test]
fn activity_counts_active_days_in_range() {
    let now = local(2026, 12, 11, 12, 0);
    let index = index(vec![file(
        Agent::Codex,
        "x",
        vec![
            bucket(&local(2026, 12, 11, 9, 0), "gpt-6.2-sol", "/a", 0),
            bucket(&local(2026, 12, 10, 9, 0), "gpt-6.2-sol", "/a", 0),
            bucket(&local(2026, 12, 10, 10, 0), "gpt-6.2-sol", "/a", 0),
            bucket(&local(2026, 12, 1, 9, 0), "gpt-6.2-sol", "/a", 0),
        ],
    )]);
    let week = compute(&index, &prices(), &now, Range::Week);
    assert_eq!(week.activity.current_streak, 2);
    assert_eq!(week.activity.active_days, 2);
    assert_eq!(
        week.activity.busiest_day,
        Some((NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(), 4.))
    );
    assert_close(week.activity.average_per_active_day, 3.);

    let quarter = compute(&index, &prices(), &now, Range::Quarter);
    assert_eq!(quarter.activity.active_days, 3);
}

#[test]
fn heatmap_has_thirteen_monday_first_weeks_ending_this_week() {
    // Dec 11 2026 is a Friday.
    let now = local(2026, 12, 11, 12, 0);
    let index = index(vec![file(
        Agent::Claude,
        "c",
        vec![bucket(
            &local(2026, 12, 7, 9, 0),
            "claude-opus-5-5",
            "/a",
            0,
        )],
    )]);
    let stats = compute(&index, &prices(), &now, Range::Today);
    assert_eq!(stats.heatmap.len(), HEATMAP_WEEKS);
    let this_week = stats.heatmap.last().unwrap();
    let monday = this_week[0].unwrap();
    assert_eq!(monday.date, NaiveDate::from_ymd_opt(2026, 12, 7).unwrap());
    assert_eq!(monday.level, 4);
    assert_eq!(this_week[4].unwrap().level, 0);
    assert!(
        this_week[5].is_none() && this_week[6].is_none(),
        "future days are empty"
    );
}

#[test]
fn heat_levels_scale_with_the_busiest_day() {
    assert_eq!(heat_level(0., 0, 10.), 0);
    assert_eq!(heat_level(0., 5, 10.), 1, "unpriced usage still shows");
    assert_eq!(heat_level(1., 5, 10.), 1);
    assert_eq!(heat_level(5., 5, 10.), 2);
    assert_eq!(heat_level(7.6, 5, 10.), 4);
    assert_eq!(heat_level(10., 5, 10.), 4);
}

#[test]
fn project_names_are_cwd_basenames() {
    assert_eq!(project_name("/Users/me/Projects/warp"), "warp");
    assert_eq!(project_name("/Users/me/Projects/warp/"), "warp");
    assert_eq!(project_name(""), "Unknown");
    assert_eq!(project_name("/"), "/");
}
