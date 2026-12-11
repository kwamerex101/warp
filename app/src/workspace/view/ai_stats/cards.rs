//! The cards of the AI stats panel.

use chrono::{Local, TimeZone};
use pathfinder_color::ColorU;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::theme::color::internal_colors;
use warpui::Element;
use warpui::elements::{
    Border, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Empty, Expanded, Flex,
    Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement, Radius,
    Shrinkable, SizeConstraintCondition, SizeConstraintSwitch, Text,
};
use warpui::fonts::{Properties, Weight};
use warpui::platform::Cursor;

use super::aggregate::{RankedRow, SessionSummary, Stats};
use super::charts::{self, CLAUDE_COLOR, CODEX_COLOR, agent_color};
use super::format;
use super::limits::{ClaudeLimits, LimitWindow};
use super::panel::{AiStatsPanelAction, MouseStates};
use super::parse::{Agent, CodexLimits, RateWindow};
use super::pricing::USER_PRICES_DISPLAY_PATH;

pub const CARD_GAP: f32 = 12.;
/// Below this width paired cards stack in one column.
const TWO_COLUMN_MIN_WIDTH: f32 = 520.;
const DOT_SIZE: f32 = 8.;

pub struct CardContext<'a> {
    pub appearance: &'a Appearance,
    pub stats: &'a Stats,
    pub mouse: &'a MouseStates,
    pub claude_limits: Option<&'a ClaudeLimits>,
    /// Unix seconds.
    pub now: i64,
}

impl CardContext<'_> {
    fn text(&self, text: impl Into<String>, size: f32) -> Text {
        let theme = self.appearance.theme();
        Text::new(text.into(), self.appearance.ui_font_family(), size)
            .with_color(theme.main_text_color(theme.background()).into())
    }

    fn sub_text(&self, text: impl Into<String>) -> Box<dyn Element> {
        let theme = self.appearance.theme();
        Text::new(text.into(), self.appearance.ui_font_family(), 11.)
            .with_color(theme.sub_text_color(theme.background()).into())
            .finish()
    }

    fn strong(&self, text: impl Into<String>, size: f32) -> Box<dyn Element> {
        self.text(text, size)
            .with_style(Properties::default().weight(Weight::Semibold))
            .finish()
    }
}

fn dot(color: ColorU) -> Box<dyn Element> {
    Container::new(
        ConstrainedBox::new(Empty::new().finish())
            .with_width(DOT_SIZE)
            .with_height(DOT_SIZE)
            .finish(),
    )
    .with_background_color(color)
    .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
    .with_margin_right(6.)
    .finish()
}

fn spaced_row(left: Box<dyn Element>, right: Box<dyn Element>) -> Box<dyn Element> {
    Flex::row()
        .with_main_axis_size(MainAxisSize::Max)
        .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(Shrinkable::new(1., left).finish())
        .with_child(Container::new(right).with_margin_left(8.).finish())
        .finish()
}

fn gap(height: f32) -> Box<dyn Element> {
    ConstrainedBox::new(Empty::new().finish())
        .with_height(height)
        .finish()
}

/// The shared card frame: title row, then `body`.
pub fn card(
    title: &str,
    trailing: Option<Box<dyn Element>>,
    body: Box<dyn Element>,
    ctx: &CardContext,
) -> Box<dyn Element> {
    let theme = ctx.appearance.theme();
    let title = Text::new_inline(title.to_string(), ctx.appearance.ui_font_family(), 11.)
        .with_style(Properties::default().weight(Weight::Bold))
        .with_color(theme.sub_text_color(theme.background()).into())
        .finish();
    let header = match trailing {
        Some(trailing) => spaced_row(title, trailing),
        None => title,
    };
    Container::new(
        Flex::column()
            .with_child(header)
            .with_child(gap(8.))
            .with_child(body)
            .finish(),
    )
    .with_uniform_padding(12.)
    .with_background(internal_colors::fg_overlay_1(theme))
    .with_border(Border::all(1.).with_border_fill(internal_colors::fg_overlay_2(theme)))
    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.)))
    .with_margin_bottom(CARD_GAP)
    .finish()
}

/// Two elements side by side, or stacked when the panel is narrow.
pub fn pair(
    left: impl Fn() -> Box<dyn Element>,
    right: impl Fn() -> Box<dyn Element>,
) -> Box<dyn Element> {
    let two_columns = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Start)
        .with_child(Expanded::new(1., left()).finish())
        .with_child(
            ConstrainedBox::new(Empty::new().finish())
                .with_width(CARD_GAP)
                .finish(),
        )
        .with_child(Expanded::new(1., right()).finish())
        .finish();
    let one_column = Flex::column()
        .with_child(left())
        .with_child(right())
        .finish();
    SizeConstraintSwitch::new(
        two_columns,
        [(
            SizeConstraintCondition::WidthLessThan(TWO_COLUMN_MIN_WIDTH),
            one_column,
        )],
    )
    .finish()
}

fn window_name(minutes: Option<u64>) -> String {
    match minutes {
        Some(300) => "Session".to_string(),
        Some(10_080) => "Week".to_string(),
        Some(minutes) if minutes % 1440 == 0 => format!("{}d", minutes / 1440),
        Some(minutes) => format!("{}h", minutes / 60),
        None => "Limit".to_string(),
    }
}

/// A limit bar: "Week · 40% left", the bar, then "Resets in 3d 23h".
fn limit_row(
    name: &str,
    used_percent: f64,
    resets_at: Option<i64>,
    color: ColorU,
    ctx: &CardContext,
) -> Box<dyn Element> {
    // Once the reset time passes, the logged usage belongs to the previous window.
    let has_reset = resets_at.is_some_and(|resets_at| resets_at <= ctx.now);
    let used = if has_reset {
        0.
    } else {
        used_percent.clamp(0., 100.)
    };
    let reset_line = match resets_at {
        Some(_) if has_reset => "Reset since last update".to_string(),
        Some(resets_at) => format!("Resets in {}", format::duration(resets_at - ctx.now)),
        None => String::new(),
    };
    Flex::column()
        .with_child(spaced_row(
            ctx.strong(name, 12.),
            ctx.sub_text(format!("{:.0}% left", 100. - used)),
        ))
        .with_child(gap(4.))
        .with_child(charts::proportion_bar(
            (used / 100.) as f32,
            color,
            ctx.appearance,
        ))
        .with_child(gap(3.))
        .with_child(ctx.sub_text(reset_line))
        .with_child(gap(8.))
        .finish()
}

fn agent_heading(agent: Agent, badge: Option<&str>, ctx: &CardContext) -> Box<dyn Element> {
    let theme = ctx.appearance.theme();
    let mut row = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(dot(agent_color(agent)))
        .with_child(ctx.strong(agent.label(), 12.));
    if let Some(badge) = badge {
        row.add_child(
            Container::new(
                Text::new_inline(badge.to_string(), ctx.appearance.ui_font_family(), 10.)
                    .with_color(theme.sub_text_color(theme.background()).into())
                    .finish(),
            )
            .with_horizontal_padding(6.)
            .with_vertical_padding(1.)
            .with_background(internal_colors::fg_overlay_2(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
            .with_margin_left(6.)
            .finish(),
        );
    }
    Container::new(row.finish()).with_margin_bottom(8.).finish()
}

fn codex_limits_column(limits: Option<&CodexLimits>, ctx: &CardContext) -> Box<dyn Element> {
    let mut column = Flex::column().with_child(agent_heading(
        Agent::Codex,
        limits.and_then(|limits| limits.plan_type.as_deref()),
        ctx,
    ));
    let Some(limits) = limits else {
        column.add_child(ctx.sub_text("No limits reported yet"));
        return column.finish();
    };
    let windows: Vec<&RateWindow> = [&limits.primary, &limits.secondary]
        .into_iter()
        .flatten()
        .collect();
    if windows.is_empty() {
        column.add_child(ctx.sub_text("No limit windows reported"));
    }
    for window in windows {
        column.add_child(limit_row(
            &window_name(window.window_minutes),
            window.used_percent,
            window.resets_at,
            CODEX_COLOR,
            ctx,
        ));
    }
    if let Some(credits) = &limits.credits {
        let note = if credits.unlimited {
            Some("Unlimited credits".to_string())
        } else if credits.has_credits {
            Some(format!(
                "Credits: {}",
                credits.balance.as_deref().unwrap_or("available")
            ))
        } else {
            None
        };
        if let Some(note) = note {
            column.add_child(ctx.sub_text(note));
        }
    }
    column.add_child(ctx.sub_text(format!(
        "As of {}",
        format::ago(ctx.now - limits.observed_at)
    )));
    column.finish()
}

fn claude_limits_column(ctx: &CardContext) -> Box<dyn Element> {
    let mut column = Flex::column().with_child(agent_heading(Agent::Claude, None, ctx));
    let Some(limits) = ctx.claude_limits else {
        column.add_child(ctx.sub_text("Limits aren't stored locally"));
        return column.finish();
    };
    let windows: [(&str, Option<&LimitWindow>); 2] = [
        ("Session", limits.session.as_ref()),
        ("Week", limits.weekly.as_ref()),
    ];
    for (name, window) in windows {
        if let Some(window) = window {
            column.add_child(limit_row(
                name,
                window.used_percent,
                window.resets_at,
                CLAUDE_COLOR,
                ctx,
            ));
        }
    }
    column.add_child(ctx.sub_text(format!(
        "Cached by Claude Code {}",
        format::ago(ctx.now - limits.fetched_at)
    )));
    column.finish()
}

pub fn limits_card(ctx: &CardContext) -> Box<dyn Element> {
    let codex = ctx.stats.codex_limits.as_ref();
    card(
        "LIMITS",
        None,
        pair(
            || codex_limits_column(codex, ctx),
            || claude_limits_column(ctx),
        ),
        ctx,
    )
}

fn unpriced_note(ctx: &CardContext) -> Option<Box<dyn Element>> {
    let models = &ctx.stats.unpriced_models;
    if models.is_empty() {
        return None;
    }
    let tooltip = format!(
        "No price for {}. Add {} to {USER_PRICES_DISPLAY_PATH}.",
        models.join(", "),
        if models.len() == 1 { "it" } else { "them" }
    );
    let label = format!(
        "{} unpriced model{}",
        models.len(),
        if models.len() == 1 { "" } else { "s" }
    );
    Some(charts::with_tooltip(
        &ctx.mouse.unpriced,
        tooltip,
        ctx.appearance,
        || ctx.sub_text(label),
    ))
}

pub fn spending_card(ctx: &CardContext) -> Box<dyn Element> {
    let stats = ctx.stats;
    let total = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::End)
        .with_child(
            ctx.text(format::money(stats.total_cost()), 24.)
                .with_style(Properties::default().weight(Weight::Bold))
                .finish(),
        )
        .with_child(
            Container::new(ctx.sub_text("API value (est.)"))
                .with_margin_left(8.)
                .with_margin_bottom(4.)
                .finish(),
        )
        .finish();
    let split = charts::split_bar(
        &[
            (stats.cost.claude, CLAUDE_COLOR),
            (stats.cost.codex, CODEX_COLOR),
        ],
        8.,
        ctx.appearance,
    );
    let legend = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(dot(CLAUDE_COLOR))
        .with_child(ctx.sub_text(format!("Claude {}", format::money(stats.cost.claude))))
        .with_child(
            Container::new(dot(CODEX_COLOR))
                .with_margin_left(12.)
                .finish(),
        )
        .with_child(ctx.sub_text(format!("Codex {}", format::money(stats.cost.codex))))
        .finish();
    let mut column = Flex::column()
        .with_child(total)
        .with_child(gap(8.))
        .with_child(split)
        .with_child(gap(6.))
        .with_child(legend)
        .with_child(gap(8.))
        .with_child(ctx.sub_text(format!(
            "{} tokens · {} from cache",
            format::tokens(stats.tokens.total()),
            format::percent(stats.cache_share())
        )))
        .with_child(gap(2.))
        .with_child(ctx.sub_text(format!(
            "Saved by cache {}",
            format::money(stats.saved_by_cache)
        )));
    if let Some(note) = unpriced_note(ctx) {
        column.add_child(gap(2.));
        column.add_child(note);
    }
    card("SPENDING", None, column.finish(), ctx)
}

fn session_line(session: &SessionSummary) -> String {
    format!(
        "{} · {} · {} out · {}",
        super::aggregate::project_name(&session.project),
        session.model,
        format::tokens(session.output_tokens),
        format::optional_money(session.cost),
    )
}

pub fn now_card(ctx: &CardContext) -> Box<dyn Element> {
    let theme = ctx.appearance.theme();
    let mut column = Flex::column();
    if ctx.stats.live_sessions.is_empty() {
        column.add_child(ctx.strong("No active sessions", 12.));
        if let Some(last) = &ctx.stats.last_session {
            column.add_child(gap(4.));
            column.add_child(ctx.sub_text(format!(
                "Last: {} · {} · ended {}",
                last.agent.label(),
                session_line(last),
                format::ago(ctx.now - last.end)
            )));
        }
    }
    for session in &ctx.stats.live_sessions {
        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(dot(theme.ui_green_color()))
            .with_child(dot(agent_color(session.agent)))
            .with_child(Shrinkable::new(1., ctx.sub_text(session_line(session))).finish())
            .with_child(
                Container::new(ctx.sub_text(format::duration(ctx.now - session.start)))
                    .with_margin_left(8.)
                    .finish(),
            )
            .finish();
        column.add_child(Container::new(row).with_margin_bottom(4.).finish());
    }
    card("NOW", None, column.finish(), ctx)
}

pub fn trend_card(ctx: &CardContext) -> Box<dyn Element> {
    card(
        "TREND",
        Some(ctx.strong(format::money(ctx.stats.total_cost()), 12.)),
        charts::trend_chart(
            &ctx.stats.trend,
            ctx.stats.range,
            &ctx.mouse.trend_bars,
            ctx.appearance,
        ),
        ctx,
    )
}

fn ranked_rows(
    title: &str,
    rows: &[RankedRow],
    mouse_states: &[MouseStateHandle],
    tooltip: impl Fn(&RankedRow) -> String,
    ctx: &CardContext,
) -> Box<dyn Element> {
    let max = rows
        .iter()
        .map(|row| row.cost.unwrap_or_default())
        .fold(0., f64::max);
    let max_tokens = rows.iter().map(|row| row.tokens).max().unwrap_or(0);
    let mut column = Flex::column();
    if rows.is_empty() {
        column.add_child(ctx.sub_text("No usage in this range"));
    }
    for (row, mouse_state) in rows.iter().zip(mouse_states) {
        let fraction = if max > 0. {
            row.cost.unwrap_or_default() / max
        } else if max_tokens > 0 {
            row.tokens as f64 / max_tokens as f64
        } else {
            0.
        };
        let element = charts::with_tooltip(mouse_state, tooltip(row), ctx.appearance, || {
            Flex::column()
                .with_child(spaced_row(
                    ctx.sub_text(row.label.clone()),
                    ctx.strong(format::optional_money(row.cost), 11.),
                ))
                .with_child(gap(3.))
                .with_child(charts::proportion_bar(
                    fraction as f32,
                    agent_color(row.agent),
                    ctx.appearance,
                ))
                .finish()
        });
        column.add_child(Container::new(element).with_margin_bottom(8.).finish());
    }
    card(title, None, column.finish(), ctx)
}

pub fn models_and_projects(ctx: &CardContext) -> Box<dyn Element> {
    pair(
        || {
            ranked_rows(
                "MODELS",
                &ctx.stats.models,
                &ctx.mouse.model_rows,
                |row| match row.cost {
                    Some(_) => format!("{} tokens", format::tokens(row.tokens)),
                    None => format!(
                        "{} tokens · add {} to {USER_PRICES_DISPLAY_PATH} to price it",
                        format::tokens(row.tokens),
                        row.detail
                    ),
                },
                ctx,
            )
        },
        || {
            ranked_rows(
                "PROJECTS",
                &ctx.stats.projects,
                &ctx.mouse.project_rows,
                |row| row.detail.clone(),
                ctx,
            )
        },
    )
}

fn stat(label: &str, value: String, ctx: &CardContext) -> Box<dyn Element> {
    Container::new(
        Flex::column()
            .with_child(ctx.strong(value, 13.))
            .with_child(ctx.sub_text(label.to_string()))
            .finish(),
    )
    .with_margin_right(16.)
    .with_margin_bottom(6.)
    .finish()
}

pub fn activity_card(ctx: &CardContext) -> Box<dyn Element> {
    let activity = &ctx.stats.activity;
    let busiest = activity.busiest_day.map_or_else(
        || "—".to_string(),
        |(date, cost)| format!("{} · {}", date.format("%b %-d"), format::money(cost)),
    );
    let stats = warpui::elements::Wrap::row()
        .with_child(stat(
            "Current streak",
            format!("🔥 {}", activity.current_streak),
            ctx,
        ))
        .with_child(stat("Active days", activity.active_days.to_string(), ctx))
        .with_child(stat("Busiest day", busiest, ctx))
        .with_child(stat(
            "Avg / active day",
            format::money(activity.average_per_active_day),
            ctx,
        ))
        .finish();
    card(
        "ACTIVITY",
        None,
        Flex::column()
            .with_child(charts::heatmap(
                &ctx.stats.heatmap,
                &ctx.mouse.heat_cells,
                ctx.appearance,
            ))
            .with_child(gap(10.))
            .with_child(stats)
            .finish(),
        ctx,
    )
}

pub fn breakdown_card(ctx: &CardContext) -> Box<dyn Element> {
    let stats = ctx.stats;
    let tokens = &stats.tokens;
    let theme = ctx.appearance.theme();
    let accent = theme.accent().into_solid();
    let mix = [
        ("Input", tokens.input, theme.ui_yellow_color()),
        (
            "Cache write",
            tokens.cache_write(),
            theme.ui_warning_color(),
        ),
        ("Cache read", tokens.cache_read, accent),
        (
            "Output",
            tokens.output.saturating_sub(tokens.reasoning),
            theme.ui_green_color(),
        ),
        ("Reasoning", tokens.reasoning, CODEX_COLOR),
    ];
    let segments: Vec<(f64, ColorU)> = mix
        .iter()
        .map(|(_, count, color)| (*count as f64, *color))
        .collect();
    let mut legend = warpui::elements::Wrap::row();
    for (label, count, color) in mix {
        legend.add_child(
            Container::new(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(dot(color))
                    .with_child(ctx.sub_text(format!("{label} {}", format::tokens(count))))
                    .finish(),
            )
            .with_margin_right(10.)
            .with_margin_bottom(4.)
            .finish(),
        );
    }
    let longest = stats.longest_session.as_ref().map_or_else(
        || "—".to_string(),
        |session| format::duration(session.duration_seconds()),
    );
    let ratio = stats
        .output_input_ratio()
        .filter(|ratio| *ratio > 0.)
        .map_or_else(|| "—".to_string(), |ratio| format!("1 : {:.0}", 1. / ratio));
    let numbers = warpui::elements::Wrap::row()
        .with_child(stat("Sessions", stats.sessions_in_range.to_string(), ctx))
        .with_child(stat(
            "Avg / session",
            format::optional_money(stats.average_per_session()),
            ctx,
        ))
        .with_child(stat("Longest session", longest, ctx))
        .with_child(stat("Output : input", ratio, ctx))
        .finish();
    card(
        "BREAKDOWN",
        None,
        Flex::column()
            .with_child(charts::split_bar(&segments, 8., ctx.appearance))
            .with_child(gap(6.))
            .with_child(legend.finish())
            .with_child(gap(6.))
            .with_child(numbers)
            .finish(),
        ctx,
    )
}

pub fn sessions_card(ctx: &CardContext) -> Box<dyn Element> {
    let theme = ctx.appearance.theme();
    let mut column = Flex::column();
    if ctx.stats.recent_sessions.is_empty() {
        column.add_child(ctx.sub_text("No sessions in this range"));
    }
    for (session, mouse_state) in ctx
        .stats
        .recent_sessions
        .iter()
        .zip(&ctx.mouse.session_rows)
    {
        let start = Local
            .timestamp_opt(session.start, 0)
            .earliest()
            .map(|start| start.format("%b %-d %-I:%M %p").to_string())
            .unwrap_or_default();
        let detail = format!(
            "{} · {} · {}",
            session.model,
            start,
            format::duration(session.duration_seconds())
        );
        let project = session.project.clone();
        let row =
            Hoverable::new(mouse_state.clone(), |state| {
                let background = if state.is_hovered() {
                    internal_colors::fg_overlay_2(theme).into()
                } else {
                    warpui::elements::Fill::None
                };
                Container::new(
                    Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_child(dot(agent_color(session.agent)))
                        .with_child(
                            Shrinkable::new(
                                1.,
                                Flex::column()
                                    .with_child(ctx.strong(
                                        super::aggregate::project_name(&session.project),
                                        12.,
                                    ))
                                    .with_child(ctx.sub_text(detail))
                                    .finish(),
                            )
                            .finish(),
                        )
                        .with_child(ctx.strong(format::optional_money(session.cost), 11.))
                        .finish(),
                )
                .with_uniform_padding(6.)
                .with_background(background)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(AiStatsPanelAction::OpenProject(project.clone()))
            })
            .finish();
        column.add_child(row);
    }
    card(
        "SESSIONS",
        Some(ctx.sub_text("Click to open")),
        column.finish(),
        ctx,
    )
}
