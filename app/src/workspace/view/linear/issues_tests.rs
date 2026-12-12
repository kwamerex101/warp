use serde_json::json;

use super::*;

/// The flat shape: strings for status, team and project, label names, and a top-level cursor.
fn flat_page() -> Value {
    json!({
        "issues": [
            {
                "id": "ENG-12",
                "title": "Fix the flaky test",
                "url": "https://linear.app/example/issue/ENG-12/fix-the-flaky-test",
                "priority": { "value": 2, "name": "High" },
                "updatedAt": "2026-12-01T10:00:00.000Z",
                "dueDate": "2026-12-20",
                "status": "In Progress",
                "statusType": "started",
                "labels": ["Bug", "iOS"],
                "project": "Reliability",
                "team": "Engineering"
            },
            {
                "id": "ENG-9",
                "title": "Already shipped",
                "status": "Done",
                "statusType": "completed",
                "team": "Engineering"
            },
            { "id": "not-an-identifier-uuid", "title": "No usable ID" }
        ],
        "hasNextPage": true,
        "cursor": "cursor-1"
    })
}

/// The nested shape: objects for state, team, project and labels, and a `pageInfo`.
fn nested_page() -> Value {
    json!({
        "nodes": [
            {
                "identifier": "OPS-3",
                "title": "Rotate certificates",
                "priority": 1,
                "state": { "name": "Todo", "type": "unstarted", "color": "#e2e2e2" },
                "team": { "key": "OPS", "name": "Operations" },
                "project": { "name": "Security" },
                "labels": { "nodes": [ { "name": "Infra", "color": "#5e6ad2" } ] },
                "updatedAt": "not a date",
                "dueDate": null
            }
        ],
        "pageInfo": { "hasNextPage": false, "endCursor": "ignored" }
    })
}

#[test]
fn parses_the_flat_shape() {
    let page = parse_issues_page(&flat_page()).unwrap();
    assert_eq!(page.next_cursor.as_deref(), Some("cursor-1"));
    assert_eq!(
        page.issues.len(),
        2,
        "the entry without an identifier is skipped"
    );

    let issue = &page.issues[0];
    assert_eq!(issue.identifier, "ENG-12");
    assert_eq!(issue.priority, 2);
    assert_eq!(issue.updated_at, 1_796_119_200);
    assert_eq!(issue.due_date.as_deref(), Some("2026-12-20"));
    assert_eq!(issue.state.name, "In Progress");
    assert_eq!(issue.state.kind, "started");
    assert_eq!(issue.state.color, None);
    assert_eq!(
        issue.team,
        Team {
            key: "ENG".to_string(),
            name: "Engineering".to_string()
        }
    );
    assert_eq!(issue.project.as_deref(), Some("Reliability"));
    let labels: Vec<&str> = issue
        .labels
        .iter()
        .map(|label| label.name.as_str())
        .collect();
    assert_eq!(labels, ["Bug", "iOS"]);
    assert!(issue.is_open());
    assert!(!page.issues[1].is_open());
}

#[test]
fn parses_the_nested_shape() {
    let page = parse_issues_page(&nested_page()).unwrap();
    assert_eq!(page.next_cursor, None);
    let issue = &page.issues[0];
    assert_eq!(issue.identifier, "OPS-3");
    assert_eq!(issue.priority, 1);
    assert_eq!(issue.updated_at, 0);
    assert_eq!(issue.url, "");
    assert_eq!(issue.state.color.as_deref(), Some("#e2e2e2"));
    assert_eq!(issue.team.key, "OPS");
    assert_eq!(issue.project.as_deref(), Some("Security"));
    assert_eq!(
        issue.labels,
        vec![Label {
            name: "Infra".to_string(),
            color: Some("#5e6ad2".to_string())
        }]
    );
}

#[test]
fn parses_a_bare_array_without_a_cursor() {
    let page = parse_issues_page(&json!([{ "identifier": "A-1", "title": "One" }])).unwrap();
    assert_eq!(page.issues.len(), 1);
    assert_eq!(page.next_cursor, None);
}

#[test]
fn a_cursor_without_has_next_page_means_more() {
    let page = parse_issues_page(&json!({ "issues": [], "nextCursor": "c2" })).unwrap();
    assert_eq!(page.next_cursor.as_deref(), Some("c2"));
}

#[test]
fn payload_without_issues_is_malformed() {
    assert!(matches!(
        parse_issues_page(&json!({ "message": "nothing" })),
        Err(McpError::Malformed(_))
    ));
}

#[test]
fn priority_accepts_numbers_names_and_objects() {
    assert_eq!(parse_priority(Some(&json!(3))), 3);
    assert_eq!(parse_priority(Some(&json!("Urgent"))), 1);
    assert_eq!(parse_priority(Some(&json!("4"))), 4);
    assert_eq!(parse_priority(Some(&json!({ "value": 4 }))), 4);
    assert_eq!(parse_priority(Some(&json!(9))), 0);
    assert_eq!(parse_priority(None), 0);
}

#[test]
fn closed_states_are_detected_by_type_then_name() {
    let mut issue =
        parse_issue(&json!({ "id": "A-1", "title": "t", "status": "Canceled" })).unwrap();
    assert!(!issue.is_open());
    issue.state.kind = "started".to_string();
    assert!(issue.is_open());
    issue.state.kind = "canceled".to_string();
    assert!(!issue.is_open());
}

#[test]
fn list_arguments_follow_the_schema() {
    let tool = json!({
        "name": "list_issues",
        "inputSchema": {
            "type": "object",
            "properties": {
                "assignee": { "type": "string" },
                "limit": { "type": "number", "maximum": 250 },
                "orderBy": { "type": "string" },
                "fields": {
                    "type": "array",
                    "items": { "enum": ["id", "title", "status", "statusType", "team", "url"] }
                }
            }
        }
    });
    let arguments = list_issues_arguments(&tool, FetchOrder::UpdatedAt);
    assert_eq!(arguments["assignee"], "me");
    assert_eq!(arguments["limit"], 100);
    assert_eq!(arguments["orderBy"], "updatedAt");
    assert_eq!(
        arguments["fields"],
        json!(["id", "title", "url", "status", "statusType", "team"])
    );

    let by_created = list_issues_arguments(&tool, FetchOrder::CreatedAt);
    assert_eq!(by_created["orderBy"], "createdAt");

    let minimal = list_issues_arguments(&json!({ "name": "list_issues" }), FetchOrder::CreatedAt);
    assert_eq!(Value::Object(minimal), json!({ "assignee": "me" }));
}

#[test]
fn viewer_label_combines_name_and_workspace() {
    assert_eq!(
        viewer_label(&json!({ "name": "Ada", "organization": { "name": "Example" } })).as_deref(),
        Some("Ada · Example")
    );
    assert_eq!(
        viewer_label(&json!({ "user": { "displayName": "ada" } })).as_deref(),
        Some("ada")
    );
    assert_eq!(viewer_label(&json!({})), None);
}

/// Mirrors the real `list_issues` output for `assignee: "me"` with an explicit `fields` list;
/// titles and the workspace are invented.
const LIVE_SHAPE: &str = r#"{"issues":[
  {"id":"QRX-3204","title":"Tidy the onboarding copy","priority":{"value":0,"name":"No priority"},
   "url":"https://linear.app/acme-test/issue/QRX-3204/tidy-the-onboarding-copy",
   "createdAt":"2026-11-02T08:15:00.000Z","updatedAt":"2026-12-11T16:57:40.495Z","dueDate":null,"status":"Done","statusType":"completed",
   "labels":["Severity-High"],"project":"Onboarding","team":"Quarx"},
  {"id":"QRX-3310","title":"Retry failed uploads","priority":{"value":2,"name":"High"},
   "url":"https://linear.app/acme-test/issue/QRX-3310/retry-failed-uploads",
   "updatedAt":"2026-12-10T09:00:00.000Z","dueDate":"2026-12-24","status":"In Review",
   "statusType":"started","labels":[],"project":null,"team":"Quarx"}
],"hasNextPage":true,"cursor":"6f1d2c3b-0000-4000-8000-000000000000"}"#;

#[test]
fn parses_the_live_list_issues_shape() {
    let payload: Value = serde_json::from_str(LIVE_SHAPE).unwrap();
    let page = parse_issues_page(&payload).unwrap();
    assert_eq!(
        page.next_cursor.as_deref(),
        Some("6f1d2c3b-0000-4000-8000-000000000000")
    );
    assert_eq!(page.issues.len(), 2);

    let done = &page.issues[0];
    assert_eq!(done.identifier, "QRX-3204");
    assert_eq!(done.priority, 0);
    assert_eq!(done.created_at, 1_793_607_300);
    assert!(done.updated_at > done.created_at);
    assert_eq!(done.state.name, "Done");
    assert_eq!(done.state.kind, "completed");
    assert_eq!(done.state.color, None);
    assert_eq!(done.due_date, None);
    assert_eq!(done.project.as_deref(), Some("Onboarding"));
    assert_eq!(
        done.team,
        Team {
            key: "QRX".to_string(),
            name: "Quarx".to_string()
        }
    );
    assert_eq!(
        done.labels,
        vec![Label {
            name: "Severity-High".to_string(),
            color: None
        }]
    );
    assert!(!done.is_open());

    let open = &page.issues[1];
    assert_eq!(open.priority, 2);
    assert_eq!(open.due_date.as_deref(), Some("2026-12-24"));
    assert_eq!(open.project, None);
    assert!(open.labels.is_empty());
    assert!(open.updated_at > 0);
    assert_eq!(open.created_at, 0, "a missing createdAt stays 0");
    assert!(open.is_open());
    assert_eq!(workspace_slug(&open.url).as_deref(), Some("acme-test"));
}

#[test]
fn workspace_slug_needs_a_linear_issue_url() {
    assert_eq!(workspace_slug("https://example.test/acme/issue/A-1"), None);
    assert_eq!(workspace_slug("https://linear.app/acme/project/x"), None);
    assert_eq!(workspace_slug(""), None);
}
