//! Trailing activity indicator for horizontal and vertical tabs (WarpOss,
//! `FeatureFlag::LocalOnlyNoAccount`): a spinner while something in the tab is working and a
//! static dot while an agent is waiting on the user.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

use instant::Instant;
use settings::Setting as _;
use warp_core::ui::theme::WarpTheme;
use warp_features::FeatureFlag;
use warpui::color::ColorU;
use warpui::elements::animation::{Keyframe, KeyframeTimeline};
use warpui::elements::{CornerRadius, Fill, Point, Radius};
use warpui::event::DispatchedEvent;
use warpui::geometry::rect::RectF;
use warpui::geometry::vector::{Vector2F, vec2f};
use warpui::{
    AfterLayoutContext, AppContext, Element, EventContext, LayoutContext, PaintContext,
    SingletonEntity, SizeConstraint, ViewHandle,
};

use crate::ai::agent::conversation::ConversationStatus;
use crate::pane_group::PaneGroup;
use crate::terminal::cli_agent_sessions::{CLIAgentSessionStatus, CLIAgentSessionsModel};
use crate::terminal::view::TerminalView;
use crate::workspace::tab_settings::TabSettings;

/// How long a shell command must run before its tab shows the spinner, so quick commands don't
/// flicker it.
pub(crate) const COMMAND_REVEAL_DELAY: Duration = Duration::from_secs(1);

pub(crate) const INDICATOR_SIZE: f32 = 10.;
const SPINNER_DOT_COUNT: usize = 8;
const SPINNER_DOT_DIAMETER: f32 = 2.2;
const SPINNER_FRAME_MS: u64 = 90;
const ATTENTION_DOT_DIAMETER: f32 = 6.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabActivity {
    Idle,
    Working {
        /// When the spinner may first appear; `None` shows it immediately.
        visible_from: Option<Instant>,
    },
    /// An agent is blocked on a permission prompt or a question.
    NeedsAttention,
}

impl TabActivity {
    /// Folds two activities: needing attention beats working, which beats idle, and between two
    /// working states the earlier reveal time wins.
    fn merge(self, other: TabActivity) -> TabActivity {
        match (self, other) {
            (TabActivity::NeedsAttention, _) | (_, TabActivity::NeedsAttention) => {
                TabActivity::NeedsAttention
            }
            (
                TabActivity::Working { visible_from: a },
                TabActivity::Working { visible_from: b },
            ) => TabActivity::Working {
                visible_from: match (a, b) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (None, _) | (_, None) => None,
                },
            },
            (working @ TabActivity::Working { .. }, TabActivity::Idle)
            | (TabActivity::Idle, working @ TabActivity::Working { .. }) => working,
            (TabActivity::Idle, TabActivity::Idle) => TabActivity::Idle,
        }
    }
}

/// What is known about a CLI agent (Claude Code, Codex, ...) running in a terminal pane.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CliAgentSignal<'a> {
    None,
    /// A session exists but has no plugin-backed status, so busy and idle look the same.
    Untracked,
    Tracked {
        status: &'a CLIAgentSessionStatus,
        /// Whether a prompt has been submitted. Sessions register as `InProgress` before any
        /// turn, so an agent sitting at its first prompt would otherwise spin forever.
        turn_started: bool,
    },
}

/// Raw per-pane inputs to [`pane_activity`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct PaneSignals<'a> {
    pub cli_agent: CliAgentSignal<'a>,
    pub warp_agent_status: Option<&'a ConversationStatus>,
    /// Start of the running, non alt-screen shell command, if any.
    pub command_started_at: Option<Instant>,
}

pub(crate) fn pane_activity(signals: PaneSignals<'_>) -> TabActivity {
    match signals.cli_agent {
        // The agent's PTY runs a long-lived command whether or not the agent is working, so the
        // shell-command signal would spin forever; only the agent's own status counts here.
        CliAgentSignal::Tracked {
            status: CLIAgentSessionStatus::InProgress,
            turn_started: false,
        } => return TabActivity::Idle,
        CliAgentSignal::Tracked { status, .. } => return cli_agent_activity(status),
        CliAgentSignal::Untracked => return TabActivity::Idle,
        CliAgentSignal::None => {}
    }
    let warp_agent = signals
        .warp_agent_status
        .map_or(TabActivity::Idle, warp_agent_activity);
    let command = signals
        .command_started_at
        .map_or(TabActivity::Idle, |started_at| TabActivity::Working {
            visible_from: Some(started_at + COMMAND_REVEAL_DELAY),
        });
    warp_agent.merge(command)
}

fn cli_agent_activity(status: &CLIAgentSessionStatus) -> TabActivity {
    match status {
        CLIAgentSessionStatus::InProgress => TabActivity::Working { visible_from: None },
        CLIAgentSessionStatus::Blocked { .. } => TabActivity::NeedsAttention,
        CLIAgentSessionStatus::Success
        | CLIAgentSessionStatus::Failed { .. }
        | CLIAgentSessionStatus::Cancelled => TabActivity::Idle,
    }
}

fn warp_agent_activity(status: &ConversationStatus) -> TabActivity {
    match status {
        // A transient error is followed by an automatic retry, so the turn is still underway.
        ConversationStatus::InProgress | ConversationStatus::TransientError => {
            TabActivity::Working { visible_from: None }
        }
        ConversationStatus::Blocked { .. } => TabActivity::NeedsAttention,
        ConversationStatus::Success
        | ConversationStatus::Error
        | ConversationStatus::Cancelled
        | ConversationStatus::WaitingForEvents => TabActivity::Idle,
    }
}

/// Combines per-pane activities into the tab's activity, or `Idle` when the indicator is off.
pub(crate) fn tab_activity(
    flag_enabled: bool,
    setting_enabled: bool,
    panes: impl IntoIterator<Item = TabActivity>,
) -> TabActivity {
    if !flag_enabled || !setting_enabled {
        return TabActivity::Idle;
    }
    panes
        .into_iter()
        .fold(TabActivity::Idle, |acc, pane| acc.merge(pane))
}

fn indicator_enabled(app: &AppContext) -> bool {
    FeatureFlag::LocalOnlyNoAccount.is_enabled()
        && *TabSettings::as_ref(app).show_activity_indicator.value()
}

fn terminal_view_activity(terminal_view: &TerminalView, app: &AppContext) -> TabActivity {
    let sessions = CLIAgentSessionsModel::as_ref(app);
    let cli_agent = match sessions.session(terminal_view.id()) {
        Some(session) if session.supports_rich_status() => CliAgentSignal::Tracked {
            status: &session.status,
            turn_started: sessions.has_seen_prompt_submit(terminal_view.id()),
        },
        Some(_) => CliAgentSignal::Untracked,
        None => CliAgentSignal::None,
    };
    let warp_agent_status = terminal_view.selected_conversation_status_for_display(app);
    pane_activity(PaneSignals {
        cli_agent,
        warp_agent_status: warp_agent_status.as_ref(),
        command_started_at: terminal_view.running_command_started_at(),
    })
}

/// The terminal panes a tab indicator watches, with their activity when it was built.
///
/// Kept as live handles because things like a command switching to the alt screen, or a delayed
/// reveal coming due, don't re-render the tab bar; the indicator re-reads them on every frame.
#[derive(Clone, Default)]
pub(crate) struct TabActivitySource {
    terminal_views: Vec<ViewHandle<TerminalView>>,
    initial: Option<TabActivity>,
}

impl TabActivitySource {
    /// Watches every terminal pane in `pane_group`.
    pub(crate) fn for_pane_group(pane_group: &PaneGroup, app: &AppContext) -> Self {
        if !indicator_enabled(app) {
            return Self::default();
        }
        Self::for_terminal_views(pane_group.terminal_views(app), app)
    }

    /// Watches a single terminal pane.
    pub(crate) fn for_terminal_view(
        terminal_view: ViewHandle<TerminalView>,
        app: &AppContext,
    ) -> Self {
        if !indicator_enabled(app) {
            return Self::default();
        }
        Self::for_terminal_views(vec![terminal_view], app)
    }

    fn for_terminal_views(terminal_views: Vec<ViewHandle<TerminalView>>, app: &AppContext) -> Self {
        let initial = Some(Self::activity_of(&terminal_views, app));
        Self {
            terminal_views,
            initial,
        }
    }

    fn activity_of(terminal_views: &[ViewHandle<TerminalView>], app: &AppContext) -> TabActivity {
        tab_activity(
            FeatureFlag::LocalOnlyNoAccount.is_enabled(),
            *TabSettings::as_ref(app).show_activity_indicator.value(),
            terminal_views
                .iter()
                .map(|view| terminal_view_activity(view.as_ref(app), app)),
        )
    }
}

/// Renders the indicator, or `None` when the source was idle when built. `leading_gap` and
/// `trailing_gap` belong to the element so a hidden indicator takes no space at all.
pub(crate) fn render_tab_activity_indicator(
    source: &TabActivitySource,
    theme: &WarpTheme,
    leading_gap: f32,
    trailing_gap: f32,
) -> Option<Box<dyn Element>> {
    let activity = source.initial?;
    if matches!(activity, TabActivity::Idle) {
        return None;
    }
    Some(Box::new(TabActivityIndicator {
        terminal_views: source.terminal_views.clone(),
        activity,
        spinner_color: theme.sub_text_color(theme.background()).into_solid(),
        attention_color: theme.accent().into_solid(),
        leading_gap,
        trailing_gap,
        revealed: false,
        size: None,
        origin: None,
    }))
}

/// Shared phase origin so every spinner turns in step and rebuilding the tab bar doesn't reset
/// the animation.
static SPINNER_EPOCH: OnceLock<Instant> = OnceLock::new();

static SPINNER_TIMELINE: LazyLock<KeyframeTimeline<usize>> = LazyLock::new(|| {
    KeyframeTimeline::new(
        (0..SPINNER_DOT_COUNT).map(|frame| Keyframe::from_millis(frame, SPINNER_FRAME_MS)),
    )
});

struct TabActivityIndicator {
    terminal_views: Vec<ViewHandle<TerminalView>>,
    activity: TabActivity,
    spinner_color: ColorU,
    attention_color: ColorU,
    leading_gap: f32,
    trailing_gap: f32,
    revealed: bool,
    size: Option<Vector2F>,
    origin: Option<Point>,
}

impl TabActivityIndicator {
    fn reveal_at(&self) -> Option<Instant> {
        match self.activity {
            TabActivity::Working { visible_from } => visible_from,
            TabActivity::Idle | TabActivity::NeedsAttention => None,
        }
    }

    fn paint_dot(center: Vector2F, diameter: f32, color: ColorU, ctx: &mut PaintContext) {
        let half = diameter / 2.;
        ctx.scene
            .draw_rect_with_hit_recording(RectF::new(
                center - vec2f(half, half),
                vec2f(diameter, diameter),
            ))
            .with_background(Fill::Solid(color))
            .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)));
    }

    fn paint_spinner(&self, center: Vector2F, ctx: &mut PaintContext) {
        let epoch = *SPINNER_EPOCH.get_or_init(Instant::now);
        let head = *SPINNER_TIMELINE.value_at(epoch.elapsed());
        let ring_radius = (INDICATOR_SIZE - SPINNER_DOT_DIAMETER) / 2.;
        for dot in 0..SPINNER_DOT_COUNT {
            let angle = dot as f32 * TAU / SPINNER_DOT_COUNT as f32 - FRAC_PI_2;
            let steps_behind_head = (head + SPINNER_DOT_COUNT - dot) % SPINNER_DOT_COUNT;
            let opacity = (1. - steps_behind_head as f32 * 0.12).max(0.2);
            let mut color = self.spinner_color;
            color.a = (color.a as f32 * opacity) as u8;
            let offset = vec2f(angle.cos(), angle.sin()) * ring_radius;
            Self::paint_dot(center + offset, SPINNER_DOT_DIAMETER, color, ctx);
        }
        ctx.repaint_after(Duration::from_millis(SPINNER_FRAME_MS));
    }
}

impl Element for TabActivityIndicator {
    fn layout(
        &mut self,
        constraint: SizeConstraint,
        _ctx: &mut LayoutContext,
        app: &AppContext,
    ) -> Vector2F {
        self.activity = TabActivitySource::activity_of(&self.terminal_views, app);
        self.revealed = match self.activity {
            TabActivity::Idle => false,
            TabActivity::Working { .. } | TabActivity::NeedsAttention => {
                self.reveal_at().is_none_or(|at| Instant::now() >= at)
            }
        };
        let size = if self.revealed {
            vec2f(
                self.leading_gap + INDICATOR_SIZE + self.trailing_gap,
                INDICATOR_SIZE,
            )
            .min(constraint.max)
        } else {
            Vector2F::zero()
        };
        self.size = Some(size);
        size
    }

    fn after_layout(&mut self, _ctx: &mut AfterLayoutContext, _app: &AppContext) {}

    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, _app: &AppContext) {
        self.origin = Some(Point::from_vec2f(origin, ctx.scene.z_index()));
        if !self.revealed {
            if let Some(reveal_at) = self.reveal_at() {
                ctx.repaint_at(reveal_at);
            }
            return;
        }
        let center = origin + vec2f(self.leading_gap + INDICATOR_SIZE / 2., INDICATOR_SIZE / 2.);
        match self.activity {
            TabActivity::Working { .. } => self.paint_spinner(center, ctx),
            TabActivity::NeedsAttention => {
                Self::paint_dot(center, ATTENTION_DOT_DIAMETER, self.attention_color, ctx)
            }
            TabActivity::Idle => {}
        }
    }

    fn size(&self) -> Option<Vector2F> {
        self.size
    }

    fn origin(&self) -> Option<Point> {
        self.origin
    }

    fn dispatch_event(
        &mut self,
        _event: &DispatchedEvent,
        _ctx: &mut EventContext,
        _app: &AppContext,
    ) -> bool {
        false
    }
}

#[cfg(test)]
#[path = "tab_activity_tests.rs"]
mod tests;
