//! The user's open issues, fetched through the Linear MCP server's `list_issues` tool. Tool
//! results are loosely specified text, so parsing accepts the shapes Linear is known to use and
//! skips what it can't read.

use serde_json::{Map, Value, json};

use super::list::FetchOrder;
use super::mcp::{self, McpError, Session};

pub const MAX_ISSUES: usize = 250;
const PAGE_SIZE: u64 = 100;
/// Bounds the work when many assigned issues are closed, since `list_issues` can't exclude them.
const MAX_PAGES: usize = 6;
const LIST_ISSUES_TOOL: &str = "list_issues";
const WHOAMI_TOOL: &str = "whoami";
/// Fields to ask `list_issues` for, when its schema offers a `fields` selector.
const WANTED_FIELDS: &[&str] = &[
    "id",
    "title",
    "url",
    "priority",
    "createdAt",
    "updatedAt",
    "dueDate",
    "status",
    "statusType",
    "labels",
    "project",
    "team",
];
const CLOSED_STATE_TYPES: &[&str] = &["completed", "canceled"];
const CLOSED_STATE_NAMES: &[&str] = &["done", "canceled", "cancelled", "duplicate"];

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub identifier: String,
    pub title: String,
    pub url: String,
    /// 0 = none, 1 = urgent, 2 = high, 3 = medium, 4 = low.
    pub priority: u8,
    /// Unix seconds; 0 if missing or unparsable.
    pub updated_at: i64,
    /// Unix seconds; 0 if missing or unparsable.
    pub created_at: i64,
    /// `YYYY-MM-DD`.
    pub due_date: Option<String>,
    pub state: WorkflowState,
    pub team: Team,
    pub project: Option<String>,
    pub labels: Vec<Label>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkflowState {
    pub name: String,
    /// Linear's state type (`started`, `completed`, …); empty when not returned.
    pub kind: String,
    /// `#rrggbb`.
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Team {
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub color: Option<String>,
}

impl Issue {
    pub fn is_open(&self) -> bool {
        if !self.state.kind.is_empty() {
            return !CLOSED_STATE_TYPES.contains(&self.state.kind.to_lowercase().as_str());
        }
        !CLOSED_STATE_NAMES.contains(&self.state.name.to_lowercase().as_str())
    }
}

/// Everything one refresh fetched.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Who is signed in, e.g. "Ada Lovelace · Example Inc", if Linear says.
    pub viewer: Option<String>,
    pub issues: Vec<Issue>,
    /// Whether more open issues may exist beyond what was fetched.
    pub truncated: bool,
    /// The timestamp the pages were fetched by.
    pub order: FetchOrder,
}

#[derive(Debug, PartialEq)]
pub struct Page {
    pub issues: Vec<Issue>,
    pub next_cursor: Option<String>,
}

fn string<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
        .filter(|text| !text.is_empty())
}

fn looks_like_identifier(text: &str) -> bool {
    text.split_once('-').is_some_and(|(team, number)| {
        !team.is_empty()
            && team.chars().all(|ch| ch.is_ascii_alphanumeric())
            && !number.is_empty()
            && number.chars().all(|ch| ch.is_ascii_digit())
    })
}

fn parse_priority(value: Option<&Value>) -> u8 {
    let number = match value {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::Object(object)) => object.get("value").and_then(Value::as_f64),
        Some(Value::String(name)) => match name.to_lowercase().as_str() {
            "urgent" => Some(1.),
            "high" => Some(2.),
            "medium" => Some(3.),
            "low" => Some(4.),
            _ => name.parse().ok(),
        },
        Some(Value::Null | Value::Bool(_) | Value::Array(_)) | None => None,
    };
    number
        .filter(|number| (0.0..=4.0).contains(number))
        .map_or(0, |number| number.round() as u8)
}

/// A field that is either a plain name or an object with a `name`.
fn name_of(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(name) => Some(name.clone()),
        object @ Value::Object(_) => string(object, &["name"]).map(str::to_string),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => None,
    }
    .filter(|name| !name.is_empty())
}

fn parse_state(issue: &Value) -> WorkflowState {
    let raw = issue.get("status").or_else(|| issue.get("state"));
    let mut state = WorkflowState {
        name: name_of(raw).unwrap_or_default(),
        ..Default::default()
    };
    if let Some(object @ Value::Object(_)) = raw {
        state.kind = string(object, &["type"]).unwrap_or_default().to_string();
        state.color = string(object, &["color"]).map(str::to_string);
    }
    if let Some(kind) = string(issue, &["statusType", "stateType"]) {
        state.kind = kind.to_string();
    }
    state
}

fn parse_team(issue: &Value, identifier: &str) -> Team {
    let prefix = identifier.split('-').next().unwrap_or_default().to_string();
    match issue.get("team") {
        Some(object @ Value::Object(_)) => {
            let key = string(object, &["key"]).map_or(prefix, str::to_string);
            let name = string(object, &["name"]).map_or_else(|| key.clone(), str::to_string);
            Team { key, name }
        }
        Some(Value::String(name)) if !name.is_empty() => Team {
            key: prefix,
            name: name.clone(),
        },
        Some(_) | None => Team {
            key: prefix.clone(),
            name: prefix,
        },
    }
}

fn parse_labels(value: Option<&Value>) -> Vec<Label> {
    let items = match value {
        Some(Value::Array(items)) => items.as_slice(),
        Some(object @ Value::Object(_)) => object
            .get("nodes")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) | None => &[],
    };
    items
        .iter()
        .filter_map(|item| {
            let name = name_of(Some(item))?;
            let color = string(item, &["color"]).map(str::to_string);
            Some(Label { name, color })
        })
        .collect()
}

fn timestamp(issue: &Value, key: &str) -> i64 {
    string(issue, &[key])
        .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
        .map_or(0, |time| time.timestamp())
}

/// One issue from a `list_issues` result, or `None` if it lacks an ID or title.
pub fn parse_issue(issue: &Value) -> Option<Issue> {
    let identifier = string(issue, &["identifier"])
        .or_else(|| string(issue, &["id"]).filter(|id| looks_like_identifier(id)))?
        .to_string();
    let title = string(issue, &["title"])?.to_string();
    Some(Issue {
        url: string(issue, &["url"]).unwrap_or_default().to_string(),
        priority: parse_priority(issue.get("priority")),
        updated_at: timestamp(issue, "updatedAt"),
        created_at: timestamp(issue, "createdAt"),
        due_date: string(issue, &["dueDate"]).map(str::to_string),
        state: parse_state(issue),
        team: parse_team(issue, &identifier),
        project: name_of(issue.get("project")),
        labels: parse_labels(issue.get("labels")),
        identifier,
        title,
    })
}

fn issue_array(payload: &Value) -> Option<&Vec<Value>> {
    if let Value::Array(items) = payload {
        return Some(items);
    }
    ["issues", "nodes", "results", "data"]
        .iter()
        .find_map(|key| match payload.get(*key)? {
            Value::Array(items) => Some(items),
            nested @ Value::Object(_) => issue_array(nested),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
        })
}

/// Parses one page of `list_issues` output: a bare array, or an object holding the issues
/// under `issues`/`nodes` with the cursor at the top level or in `pageInfo`.
pub fn parse_issues_page(payload: &Value) -> Result<Page, McpError> {
    let items = issue_array(payload)
        .ok_or_else(|| McpError::Malformed("list_issues returned no issue list".to_string()))?;
    let page_info = payload.get("pageInfo").unwrap_or(&Value::Null);
    let cursor = string(payload, &["cursor", "nextCursor", "endCursor"])
        .or_else(|| string(page_info, &["endCursor", "cursor"]));
    let has_next_page = payload
        .get("hasNextPage")
        .or_else(|| page_info.get("hasNextPage"))
        .and_then(Value::as_bool)
        .unwrap_or(cursor.is_some());
    Ok(Page {
        issues: items.iter().filter_map(parse_issue).collect(),
        next_cursor: has_next_page.then(|| cursor.map(str::to_string)).flatten(),
    })
}

/// The values a tool's `fields` argument accepts, from its schema.
fn field_options(tool: &Value) -> Vec<&str> {
    tool.pointer("/inputSchema/properties/fields/items/enum")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Arguments for `list_issues`, using only the optional parameters its schema advertises.
pub fn list_issues_arguments(tool: &Value, order: FetchOrder) -> Map<String, Value> {
    let properties = mcp::input_properties(tool);
    let has = |name: &str| properties.iter().any(|property| property == name);
    let mut arguments = Map::new();
    arguments.insert("assignee".to_string(), json!("me"));
    if has("limit") {
        arguments.insert("limit".to_string(), json!(PAGE_SIZE));
    }
    if has("orderBy") {
        arguments.insert("orderBy".to_string(), json!(order.argument()));
    }
    if has("fields") {
        let offered = field_options(tool);
        let fields: Vec<&str> = WANTED_FIELDS
            .iter()
            .copied()
            .filter(|field| offered.is_empty() || offered.contains(field))
            .collect();
        arguments.insert("fields".to_string(), json!(fields));
    }
    arguments
}

/// "Name · Workspace" from a `whoami` result, using whichever parts it has.
pub fn viewer_label(payload: &Value) -> Option<String> {
    let user = payload.get("user").unwrap_or(payload);
    let name = string(user, &["displayName", "name", "email"]);
    let workspace = ["organization", "workspace"]
        .iter()
        .find_map(|key| name_of(payload.get(*key)).or_else(|| name_of(user.get(*key))));
    match (name, workspace) {
        (Some(name), Some(workspace)) => Some(format!("{name} · {workspace}")),
        (Some(name), None) => Some(name.to_string()),
        (None, Some(workspace)) => Some(workspace),
        (None, None) => None,
    }
}

/// The workspace slug in an issue URL (`https://linear.app/<workspace>/issue/…`), used to label
/// the panel when the server has no `whoami` tool.
pub fn workspace_slug(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    if url.host_str() != Some("linear.app") {
        return None;
    }
    let mut segments = url.path_segments()?;
    let workspace = segments.next().filter(|segment| !segment.is_empty())?;
    (segments.next() == Some("issue")).then(|| workspace.to_string())
}

/// Fetches the viewer's open assigned issues, up to [`MAX_ISSUES`].
pub async fn fetch_assigned_issues(
    client: &http_client::Client,
    access_token: &str,
    order: FetchOrder,
) -> Result<Snapshot, McpError> {
    let mut session = Session::connect(client, access_token).await?;
    let result = fetch_with_session(&mut session, order).await;
    session.close().await;
    result
}

async fn fetch_with_session(
    session: &mut Session<'_>,
    order: FetchOrder,
) -> Result<Snapshot, McpError> {
    let tools = session.list_tools().await?;
    let tool_named = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
    };
    let list_tool = tool_named(LIST_ISSUES_TOOL)
        .ok_or_else(|| McpError::Malformed(format!("the server has no {LIST_ISSUES_TOOL} tool")))?;
    let base_arguments = list_issues_arguments(list_tool, order);
    let has_whoami = tool_named(WHOAMI_TOOL).is_some();

    let mut snapshot = Snapshot {
        order,
        ..Default::default()
    };
    if has_whoami {
        match session.call_tool(WHOAMI_TOOL, json!({})).await {
            Ok(payload) => snapshot.viewer = viewer_label(&payload),
            Err(McpError::Unauthorized) => return Err(McpError::Unauthorized),
            Err(err) => log::warn!("Couldn't read the Linear user: {err}"),
        }
    }

    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut arguments = base_arguments.clone();
        if let Some(cursor) = &cursor {
            arguments.insert("cursor".to_string(), json!(cursor));
        }
        let payload = session
            .call_tool(LIST_ISSUES_TOOL, Value::Object(arguments))
            .await?;
        let page = parse_issues_page(&payload)?;
        if snapshot.viewer.is_none() {
            snapshot.viewer = page
                .issues
                .iter()
                .find_map(|issue| workspace_slug(&issue.url));
        }
        snapshot
            .issues
            .extend(page.issues.into_iter().filter(Issue::is_open));
        cursor = page.next_cursor;
        if cursor.is_none() || snapshot.issues.len() >= MAX_ISSUES {
            break;
        }
    }
    snapshot.truncated = cursor.is_some() || snapshot.issues.len() > MAX_ISSUES;
    snapshot.issues.truncate(MAX_ISSUES);
    Ok(snapshot)
}

#[cfg(test)]
#[path = "issues_tests.rs"]
mod tests;
