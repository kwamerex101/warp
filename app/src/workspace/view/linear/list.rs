//! Filtering, sorting and display text for the issue list.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use chrono::{DateTime, Datelike as _, Local, NaiveDate, TimeZone as _};
use pathfinder_color::ColorU;

use super::issues::Issue;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FilterKind {
    Status,
    Team,
    Project,
    Label,
}

impl FilterKind {
    pub const ALL: [FilterKind; 4] = [Self::Status, Self::Team, Self::Project, Self::Label];

    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Team => "Team",
            Self::Project => "Project",
            Self::Label => "Label",
        }
    }

    fn values(self, issue: &Issue) -> Vec<&str> {
        let values = match self {
            Self::Status => vec![issue.state.name.as_str()],
            Self::Team => vec![issue.team.key.as_str()],
            Self::Project => issue.project.as_deref().into_iter().collect(),
            Self::Label => issue
                .labels
                .iter()
                .map(|label| label.name.as_str())
                .collect(),
        };
        values
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect()
    }
}

/// The selected value of each filter (`None` means all) and the search text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    status: Option<String>,
    team: Option<String>,
    project: Option<String>,
    label: Option<String>,
    pub search: String,
    pub sort: SortOrder,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortOrder {
    #[default]
    UpdatedNewest,
    UpdatedOldest,
    CreatedNewest,
    CreatedOldest,
    /// Urgent first and no priority last, ties broken by most recently updated.
    Priority,
}

/// The timestamp `list_issues` orders its pages by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FetchOrder {
    #[default]
    UpdatedAt,
    CreatedAt,
}

impl FetchOrder {
    pub fn argument(self) -> &'static str {
        match self {
            Self::UpdatedAt => "updatedAt",
            Self::CreatedAt => "createdAt",
        }
    }
}

impl SortOrder {
    pub const ALL: [SortOrder; 5] = [
        Self::UpdatedNewest,
        Self::UpdatedOldest,
        Self::CreatedNewest,
        Self::CreatedOldest,
        Self::Priority,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::UpdatedNewest => "Updated (newest)",
            Self::UpdatedOldest => "Updated (oldest)",
            Self::CreatedNewest => "Created (newest)",
            Self::CreatedOldest => "Created (oldest)",
            Self::Priority => "Priority",
        }
    }

    /// Which timestamp to page by, so the fetched slice is the one this order shows first.
    pub fn fetch_order(self) -> FetchOrder {
        match self {
            Self::CreatedNewest | Self::CreatedOldest => FetchOrder::CreatedAt,
            Self::UpdatedNewest | Self::UpdatedOldest | Self::Priority => FetchOrder::UpdatedAt,
        }
    }
}

impl Filters {
    pub fn get(&self, kind: FilterKind) -> Option<&str> {
        self.slot(kind).as_deref()
    }

    pub fn set(&mut self, kind: FilterKind, value: Option<String>) {
        *self.slot_mut(kind) = value;
    }

    fn slot(&self, kind: FilterKind) -> &Option<String> {
        match kind {
            FilterKind::Status => &self.status,
            FilterKind::Team => &self.team,
            FilterKind::Project => &self.project,
            FilterKind::Label => &self.label,
        }
    }

    fn slot_mut(&mut self, kind: FilterKind) -> &mut Option<String> {
        match kind {
            FilterKind::Status => &mut self.status,
            FilterKind::Team => &mut self.team,
            FilterKind::Project => &mut self.project,
            FilterKind::Label => &mut self.label,
        }
    }

    pub fn matches(&self, issue: &Issue) -> bool {
        let filters_match = FilterKind::ALL
            .into_iter()
            .all(|kind| match self.get(kind) {
                Some(selected) => kind.values(issue).contains(&selected),
                None => true,
            });
        filters_match && self.matches_search(issue)
    }

    fn matches_search(&self, issue: &Issue) -> bool {
        let query = self.search.trim().to_lowercase();
        query.is_empty()
            || issue.identifier.to_lowercase().contains(&query)
            || issue.title.to_lowercase().contains(&query)
    }
}

/// The distinct values of `kind` across `issues`, sorted, for the filter's option list.
pub fn filter_options(issues: &[Issue], kind: FilterKind) -> Vec<String> {
    issues
        .iter()
        .flat_map(|issue| kind.values(issue))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// Urgent first, then high, medium and low, with "no priority" last.
fn priority_rank(priority: u8) -> u8 {
    match priority {
        1..=4 => priority,
        _ => 5,
    }
}

/// Orders by a timestamp, newest or oldest first, with missing (0) timestamps always last.
fn by_time(a: i64, b: i64, newest_first: bool) -> Ordering {
    match (a > 0, b > 0) {
        (true, true) if newest_first => b.cmp(&a),
        (true, true) => a.cmp(&b),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => Ordering::Equal,
    }
}

fn compare(a: &Issue, b: &Issue, sort: SortOrder) -> Ordering {
    let primary = match sort {
        SortOrder::UpdatedNewest => by_time(a.updated_at, b.updated_at, true),
        SortOrder::UpdatedOldest => by_time(a.updated_at, b.updated_at, false),
        SortOrder::CreatedNewest => by_time(a.created_at, b.created_at, true),
        SortOrder::CreatedOldest => by_time(a.created_at, b.created_at, false),
        SortOrder::Priority => priority_rank(a.priority).cmp(&priority_rank(b.priority)),
    };
    primary
        .then_with(|| by_time(a.updated_at, b.updated_at, true))
        .then_with(|| a.identifier.cmp(&b.identifier))
}

/// The issues that pass `filters`, in the filters' sort order.
pub fn visible_issues<'a>(issues: &'a [Issue], filters: &Filters) -> Vec<&'a Issue> {
    let mut visible: Vec<&Issue> = issues
        .iter()
        .filter(|issue| filters.matches(issue))
        .collect();
    visible.sort_by(|a, b| compare(a, b, filters.sort));
    visible
}

/// "2h ago" within the last week, then a short date ("12 Nov"), with the year when it isn't
/// `now`'s year.
pub fn relative_time(timestamp: i64, now: DateTime<Local>) -> Option<String> {
    let time = Local
        .timestamp_opt(timestamp, 0)
        .single()
        .filter(|_| timestamp > 0)?;
    let seconds = (now - time).num_seconds().max(0);
    Some(match seconds {
        0..60 => "just now".to_string(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86_400 => format!("{}h ago", seconds / 3600),
        86_400..604_800 => format!("{}d ago", seconds / 86_400),
        _ if time.year() == now.year() => time.format("%-d %b").to_string(),
        _ => time.format("%-d %b %Y").to_string(),
    })
}

/// The full local date and time, for tooltips.
pub fn full_time(timestamp: i64) -> Option<String> {
    Local
        .timestamp_opt(timestamp, 0)
        .single()
        .filter(|_| timestamp > 0)
        .map(|time| time.format("%a %-d %b %Y, %H:%M").to_string())
}

/// What a row click puts at the cursor: the ID and a space, ready for the rest of the prompt.
pub fn insert_text(identifier: &str) -> String {
    format!("{} ", identifier.trim())
}

pub fn priority_label(priority: u8) -> &'static str {
    match priority {
        1 => "Urgent",
        2 => "High",
        3 => "Medium",
        4 => "Low",
        _ => "No priority",
    }
}

/// A compact glyph for the priority column.
pub fn priority_glyph(priority: u8) -> &'static str {
    match priority {
        1 => "!",
        2 => "▮▮▮",
        3 => "▮▮▯",
        4 => "▮▯▯",
        _ => "···",
    }
}

/// `Due Dec 20`, with the year only when it isn't `this_year`.
pub fn due_label(due_date: &str, this_year: i32) -> Option<String> {
    let date = NaiveDate::parse_from_str(due_date, "%Y-%m-%d").ok()?;
    let format = if date.year() == this_year {
        "%b %-d"
    } else {
        "%b %-d, %Y"
    };
    Some(format!("Due {}", date.format(format)))
}

/// Parses Linear's `#rrggbb` (or `#rgb`) colours.
pub fn parse_hex_color(hex: &str) -> Option<ColorU> {
    let digits = hex.strip_prefix('#')?;
    if !digits.is_ascii() {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&digits[range], 16).ok();
    match digits.len() {
        6 => Some(ColorU::new(
            channel(0..2)?,
            channel(2..4)?,
            channel(4..6)?,
            255,
        )),
        3 => {
            let short = |index: usize| channel(index..index + 1).map(|value| value * 17);
            Some(ColorU::new(short(0)?, short(1)?, short(2)?, 255))
        }
        _ => None,
    }
}

/// Linear's default colour for a workflow state type, for results that carry no state colour.
pub fn state_type_color(kind: &str) -> Option<ColorU> {
    let hex = match kind.to_lowercase().as_str() {
        "triage" => "#fc7840",
        "backlog" => "#bec2c8",
        "unstarted" => "#e2e2e2",
        "started" => "#f2c94c",
        "completed" => "#5e6ad2",
        "canceled" => "#95a2b3",
        _ => return None,
    };
    parse_hex_color(hex)
}

/// Opening only Linear's own pages keeps a crafted API response from launching other schemes.
pub fn is_linear_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host == "linear.app" || host.ends_with(".linear.app"))
    })
}

#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;
