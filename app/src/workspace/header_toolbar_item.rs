use serde::{Deserialize, Serialize};
use settings::Setting as _;
use warp_core::ui::icons::Icon;
use warp_features::FeatureFlag;
use warp_server_auth::auth_state::AuthStateProvider;
use warpui::{AppContext, SingletonEntity};

use crate::settings::AISettings;
use crate::workspace::tab_settings::TabSettings;

/// A configurable item in the vertical tabs header toolbar.
///
/// Each variant represents a panel toggle button that can be placed on either
/// the left or right side of the toolbar. The side determines which side of the
/// main content area the panel opens on.
#[derive(
    Clone,
    Debug,
    Eq,
    PartialEq,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    settings_value::SettingsValue,
)]
#[schemars(rename_all = "snake_case")]
pub enum HeaderToolbarItemKind {
    TabsPanel,
    ToolsPanel,
    AgentManagement,
    CodeReview,
    NotificationsMailbox,
    IMirror,
    AiStats,
    Linear,
    Notes,
    Browser,
    SessionHistory,
}

impl HeaderToolbarItemKind {
    pub fn display_label(&self) -> &'static str {
        match self {
            Self::TabsPanel => "Tabs Panel",
            Self::ToolsPanel => "Tools Panel",
            Self::AgentManagement => "Agent Management",
            Self::CodeReview => "Code Review",
            Self::NotificationsMailbox => "Notifications",
            Self::IMirror => "iMirror",
            Self::AiStats => "AI stats",
            Self::Linear => "Linear",
            Self::Notes => "Notes",
            Self::Browser => "Browser",
            Self::SessionHistory => "Sessions",
        }
    }

    pub fn icon(&self) -> Icon {
        match self {
            Self::TabsPanel => Icon::Menu,
            Self::ToolsPanel => Icon::Tool2,
            Self::AgentManagement => Icon::Grid,
            Self::CodeReview => Icon::Diff,
            Self::NotificationsMailbox => Icon::Inbox,
            Self::IMirror => Icon::Phone01,
            Self::AiStats => Icon::BarChart,
            Self::Linear => Icon::LinearIssues,
            Self::Notes => Icon::Notebook,
            Self::Browser => Icon::Globe,
            Self::SessionHistory => Icon::Eye,
        }
    }

    /// Whether this item is supported on the current platform/configuration
    /// (feature flags, compile-time features, AI enabled, auth state).
    /// Does not check user show/hide preferences — use `is_available` for that.
    pub fn is_supported(&self, app: &AppContext) -> bool {
        match self {
            Self::TabsPanel => {
                FeatureFlag::VerticalTabs.is_enabled()
                    && *TabSettings::as_ref(app).use_vertical_tabs
            }
            Self::ToolsPanel => true,
            Self::AgentManagement => {
                let is_web_anonymous_user = AuthStateProvider::as_ref(app)
                    .get()
                    .is_user_web_anonymous_user()
                    .unwrap_or_default();
                AISettings::as_ref(app).is_any_ai_enabled(app)
                    && FeatureFlag::AgentManagementView.is_enabled()
                    && !is_web_anonymous_user
            }
            Self::CodeReview => cfg!(feature = "local_fs"),
            Self::NotificationsMailbox => FeatureFlag::HOANotifications.is_enabled(),
            Self::IMirror => Self::is_imirror_supported(),
            Self::AiStats => Self::is_ai_stats_supported(),
            Self::Linear => Self::is_linear_supported(),
            Self::Notes => Self::is_notes_supported(),
            Self::Browser => Self::is_browser_supported(),
            Self::SessionHistory => Self::is_session_history_supported(),
        }
    }

    /// iMirror is a macOS app and its panel ships only in the personal local-only build.
    pub fn is_imirror_supported() -> bool {
        cfg!(target_os = "macos") && FeatureFlag::LocalOnlyNoAccount.is_enabled()
    }

    /// The AI stats panel reads local agent logs and ships only in the personal local-only build.
    pub fn is_ai_stats_supported() -> bool {
        cfg!(target_os = "macos") && FeatureFlag::LocalOnlyNoAccount.is_enabled()
    }

    /// The Linear panel signs in with the user's own OAuth app and ships only in the personal
    /// local-only build.
    pub fn is_linear_supported() -> bool {
        cfg!(target_os = "macos") && FeatureFlag::LocalOnlyNoAccount.is_enabled()
    }

    /// The notes scratchpad reads and writes a file under the home directory and ships only in the
    /// personal local-only build.
    pub fn is_notes_supported() -> bool {
        cfg!(target_os = "macos") && FeatureFlag::LocalOnlyNoAccount.is_enabled()
    }

    /// The browser panel runs a local Chrome and ships only in the personal local-only build on
    /// macOS.
    pub fn is_browser_supported() -> bool {
        cfg!(target_os = "macos") && FeatureFlag::LocalOnlyNoAccount.is_enabled()
    }

    /// Session history reads local Claude Code and Codex logs and ships only in the personal
    /// local-only build.
    pub fn is_session_history_supported() -> bool {
        cfg!(target_os = "macos") && FeatureFlag::LocalOnlyNoAccount.is_enabled()
    }

    /// Whether this item should be shown in the toolbar.
    /// Checks both `is_supported` and user show/hide preferences.
    pub fn is_available(&self, app: &AppContext) -> bool {
        if !self.is_supported(app) {
            return false;
        }
        match self {
            Self::CodeReview => *TabSettings::as_ref(app).show_code_review_button.value(),
            Self::NotificationsMailbox => *AISettings::as_ref(app).show_agent_notifications,
            _ => true,
        }
    }

    /// Whether this item opens a side panel (as opposed to replacing the content
    /// area or opening a popover).
    pub fn is_panel(&self) -> bool {
        matches!(self, Self::TabsPanel | Self::ToolsPanel | Self::CodeReview)
    }

    pub fn default_left() -> Vec<Self> {
        let mut items = vec![Self::TabsPanel, Self::ToolsPanel];
        if Self::is_imirror_supported() {
            items.push(Self::IMirror);
        }
        if Self::is_ai_stats_supported() {
            items.push(Self::AiStats);
        }
        if Self::is_linear_supported() {
            items.push(Self::Linear);
        }
        if Self::is_notes_supported() {
            items.push(Self::Notes);
        }
        if Self::is_browser_supported() {
            items.push(Self::Browser);
        }
        items.push(Self::AgentManagement);
        items
    }

    pub fn default_right() -> Vec<Self> {
        let mut items = vec![Self::CodeReview];
        if Self::is_session_history_supported() {
            items.push(Self::SessionHistory);
        }
        items.push(Self::NotificationsMailbox);
        items
    }

    /// All toolbar item variants (availability filtering is done at the call site).
    pub fn all_items() -> Vec<Self> {
        vec![
            Self::TabsPanel,
            Self::ToolsPanel,
            Self::AgentManagement,
            Self::CodeReview,
            Self::NotificationsMailbox,
            Self::IMirror,
            Self::AiStats,
            Self::Linear,
            Self::Notes,
            Self::Browser,
            Self::SessionHistory,
        ]
    }
}

#[cfg(test)]
#[path = "header_toolbar_item_tests.rs"]
mod tests;
