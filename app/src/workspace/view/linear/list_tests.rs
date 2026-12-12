use chrono::{DateTime, Local};

use super::*;
use crate::workspace::view::linear::issues::{Label, Team, WorkflowState};

fn issue(identifier: &str, title: &str, priority: u8, updated_at: i64) -> Issue {
    Issue {
        identifier: identifier.to_string(),
        title: title.to_string(),
        url: format!("https://linear.app/example/issue/{identifier}"),
        priority,
        updated_at,
        created_at: 0,
        due_date: None,
        state: WorkflowState {
            name: "Todo".to_string(),
            kind: "unstarted".to_string(),
            color: Some("#e2e2e2".to_string()),
        },
        team: Team {
            key: "ENG".to_string(),
            name: "Engineering".to_string(),
        },
        project: None,
        labels: Vec::new(),
    }
}

fn identifiers(issues: &[&Issue]) -> Vec<String> {
    issues
        .iter()
        .map(|issue| issue.identifier.clone())
        .collect()
}

fn fixture() -> Vec<Issue> {
    let mut started = issue("ENG-1", "Fix login crash", 3, 100);
    started.state.name = "In Progress".to_string();
    started.project = Some("Auth".to_string());
    started.labels = vec![
        Label {
            name: "Bug".to_string(),
            color: Some("#f00".to_string()),
        },
        Label {
            name: "iOS".to_string(),
            color: Some("#00f".to_string()),
        },
    ];
    let mut ops = issue("OPS-7", "Rotate certificates", 1, 50);
    ops.team.key = "OPS".to_string();
    ops.labels = vec![Label {
        name: "Bug".to_string(),
        color: Some("#f00".to_string()),
    }];
    vec![
        started,
        ops,
        issue("ENG-2", "No priority task", 0, 900),
        issue("ENG-3", "Newer medium task", 3, 300),
        issue("ENG-4", "Low task", 4, 10),
    ]
}

#[test]
fn sorts_by_priority_then_most_recently_updated() {
    let issues = fixture();
    let filters = Filters {
        sort: SortOrder::Priority,
        ..Default::default()
    };
    let visible = visible_issues(&issues, &filters);
    assert_eq!(
        identifiers(&visible),
        ["OPS-7", "ENG-3", "ENG-1", "ENG-4", "ENG-2"]
    );
}

#[test]
fn each_filter_narrows_the_list() {
    let issues = fixture();
    let mut filters = Filters::default();

    filters.set(FilterKind::Team, Some("OPS".to_string()));
    assert_eq!(identifiers(&visible_issues(&issues, &filters)), ["OPS-7"]);

    filters.set(FilterKind::Team, None);
    filters.set(FilterKind::Status, Some("In Progress".to_string()));
    assert_eq!(identifiers(&visible_issues(&issues, &filters)), ["ENG-1"]);

    filters.set(FilterKind::Status, None);
    filters.set(FilterKind::Project, Some("Auth".to_string()));
    assert_eq!(identifiers(&visible_issues(&issues, &filters)), ["ENG-1"]);

    filters.set(FilterKind::Project, None);
    filters.set(FilterKind::Label, Some("Bug".to_string()));
    // The default sort is most recently updated first.
    assert_eq!(
        identifiers(&visible_issues(&issues, &filters)),
        ["ENG-1", "OPS-7"]
    );
    assert_eq!(filters.get(FilterKind::Label), Some("Bug"));
}

#[test]
fn search_matches_identifier_and_title_case_insensitively() {
    let issues = fixture();
    let mut filters = Filters {
        search: "  eng-3 ".to_string(),
        ..Default::default()
    };
    assert_eq!(identifiers(&visible_issues(&issues, &filters)), ["ENG-3"]);
    filters.search = "CERTIFICATES".to_string();
    assert_eq!(identifiers(&visible_issues(&issues, &filters)), ["OPS-7"]);
    filters.search = "nothing matches".to_string();
    assert!(visible_issues(&issues, &filters).is_empty());
}

#[test]
fn filter_options_are_distinct_and_sorted() {
    let issues = fixture();
    assert_eq!(
        filter_options(&issues, FilterKind::Status),
        ["In Progress", "Todo"]
    );
    assert_eq!(filter_options(&issues, FilterKind::Team), ["ENG", "OPS"]);
    assert_eq!(filter_options(&issues, FilterKind::Project), ["Auth"]);
    assert_eq!(filter_options(&issues, FilterKind::Label), ["Bug", "iOS"]);
    assert!(filter_options(&[], FilterKind::Label).is_empty());
}

#[test]
fn insert_text_is_the_id_and_a_trailing_space() {
    assert_eq!(insert_text("BKE-3204"), "BKE-3204 ");
    assert_eq!(insert_text(" BKE-3204\n"), "BKE-3204 ");
}

#[test]
fn priority_labels_and_glyphs() {
    assert_eq!(priority_label(1), "Urgent");
    assert_eq!(priority_label(0), "No priority");
    assert_eq!(priority_glyph(1), "!");
    assert_eq!(priority_glyph(9), "···");
}

#[test]
fn due_labels_show_the_year_only_when_needed() {
    assert_eq!(due_label("2026-12-20", 2026).as_deref(), Some("Due Dec 20"));
    assert_eq!(
        due_label("2027-01-05", 2026).as_deref(),
        Some("Due Jan 5, 2027")
    );
    assert_eq!(due_label("soon", 2026), None);
}

#[test]
fn only_linear_https_urls_open() {
    assert!(is_linear_url("https://linear.app/example/issue/ENG-1"));
    assert!(!is_linear_url("http://linear.app/example/issue/ENG-1"));
    assert!(!is_linear_url("https://linear.app.evil.test/x"));
    assert!(!is_linear_url("file:///etc/passwd"));
    assert!(!is_linear_url("not a url"));
}

#[test]
fn hex_colors_parse() {
    assert_eq!(
        parse_hex_color("#f2c94c"),
        Some(ColorU::new(0xf2, 0xc9, 0x4c, 255))
    );
    assert_eq!(parse_hex_color("#f00"), Some(ColorU::new(255, 0, 0, 255)));
    assert_eq!(parse_hex_color("f2c94c"), None);
    assert_eq!(parse_hex_color("#zzzzzz"), None);
    assert_eq!(parse_hex_color("#ééé"), None);
}

#[test]
fn state_types_have_default_colors() {
    assert_eq!(
        state_type_color("started"),
        Some(ColorU::new(0xf2, 0xc9, 0x4c, 255))
    );
    for kind in ["triage", "backlog", "unstarted", "completed", "Canceled"] {
        assert!(state_type_color(kind).is_some(), "{kind}");
    }
    assert_eq!(state_type_color(""), None);
}

fn dated(identifier: &str, priority: u8, updated_at: i64, created_at: i64) -> Issue {
    Issue {
        created_at,
        ..issue(identifier, identifier, priority, updated_at)
    }
}

/// Covers ties, a missing created date (C-4) and a missing updated date (C-5).
fn dated_fixture() -> Vec<Issue> {
    vec![
        dated("C-1", 2, 300, 10),
        dated("C-2", 1, 100, 30),
        dated("C-3", 0, 300, 20),
        dated("C-4", 2, 200, 0),
        dated("C-5", 3, 0, 40),
    ]
}

fn sorted(sort: SortOrder) -> Vec<String> {
    let issues = dated_fixture();
    let filters = Filters {
        sort,
        ..Default::default()
    };
    identifiers(&visible_issues(&issues, &filters))
}

#[test]
fn default_sort_is_updated_newest() {
    assert_eq!(Filters::default().sort, SortOrder::UpdatedNewest);
    // C-1 and C-3 tie on updated, so the identifier decides; a missing date goes last.
    assert_eq!(
        sorted(SortOrder::UpdatedNewest),
        ["C-1", "C-3", "C-4", "C-2", "C-5"]
    );
}

#[test]
fn updated_oldest_keeps_missing_dates_last() {
    assert_eq!(
        sorted(SortOrder::UpdatedOldest),
        ["C-2", "C-4", "C-1", "C-3", "C-5"]
    );
}

#[test]
fn created_orders_keep_missing_dates_last() {
    assert_eq!(
        sorted(SortOrder::CreatedNewest),
        ["C-5", "C-2", "C-3", "C-1", "C-4"]
    );
    assert_eq!(
        sorted(SortOrder::CreatedOldest),
        ["C-1", "C-3", "C-2", "C-5", "C-4"]
    );
}

#[test]
fn priority_ties_break_by_updated_newest() {
    // C-1 and C-4 are both High; C-1 was updated more recently. No priority (C-3) is last.
    assert_eq!(
        sorted(SortOrder::Priority),
        ["C-2", "C-1", "C-4", "C-5", "C-3"]
    );
}

#[test]
fn date_sorts_fetch_by_the_matching_timestamp() {
    assert_eq!(
        SortOrder::CreatedNewest.fetch_order(),
        FetchOrder::CreatedAt
    );
    assert_eq!(
        SortOrder::CreatedOldest.fetch_order(),
        FetchOrder::CreatedAt
    );
    assert_eq!(
        SortOrder::UpdatedOldest.fetch_order(),
        FetchOrder::UpdatedAt
    );
    assert_eq!(SortOrder::Priority.fetch_order(), FetchOrder::UpdatedAt);
    assert_eq!(FetchOrder::CreatedAt.argument(), "createdAt");
    assert_eq!(SortOrder::ALL.len(), 5);
}

fn local(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(year, month, day, hour, minute, 0)
        .single()
        .unwrap()
}

#[test]
fn recent_times_are_relative() {
    let now = local(2026, 12, 11, 15, 0);
    let ago = |seconds: i64| relative_time(now.timestamp() - seconds, now);
    assert_eq!(ago(20).as_deref(), Some("just now"));
    assert_eq!(ago(5 * 60).as_deref(), Some("5m ago"));
    assert_eq!(ago(2 * 3600 + 59).as_deref(), Some("2h ago"));
    assert_eq!(ago(3 * 86_400).as_deref(), Some("3d ago"));
    assert_eq!(ago(6 * 86_400 + 3600).as_deref(), Some("6d ago"));
    // A clock slightly ahead of Linear's doesn't produce a negative age.
    assert_eq!(ago(-30).as_deref(), Some("just now"));
}

#[test]
fn older_times_are_short_dates() {
    let now = local(2026, 12, 11, 15, 0);
    let created = local(2026, 11, 12, 9, 30).timestamp();
    assert_eq!(relative_time(created, now).as_deref(), Some("12 Nov"));
    let last_year = local(2025, 3, 4, 9, 30).timestamp();
    assert_eq!(relative_time(last_year, now).as_deref(), Some("4 Mar 2025"));
    assert_eq!(relative_time(0, now), None);
}

#[test]
fn full_time_is_local_date_and_time() {
    let time = local(2026, 11, 12, 9, 30).timestamp();
    assert_eq!(full_time(time).as_deref(), Some("Thu 12 Nov 2026, 09:30"));
    assert_eq!(full_time(0), None);
}
