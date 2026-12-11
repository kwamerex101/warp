//! Bar charts and the activity heatmap, drawn with plain WarpUI containers so they stay crisp at
//! any panel width.

use chrono::Timelike;
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::theme::color::internal_colors;
use warpui::Element;
use warpui::elements::{
    ChildAnchor, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Empty, Expanded,
    Flex, Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle, OffsetPositioning,
    ParentAnchor, ParentElement, ParentOffsetBounds, Percentage, Radius, SizeConstraintCondition,
    SizeConstraintSwitch, Stack, Text,
};
use warpui::ui_components::components::UiComponent;

use super::aggregate::{HeatCell, Range, TrendBar};
use super::format;
use super::parse::Agent;

pub const CLAUDE_COLOR: ColorU = ColorU {
    r: 0xD9,
    g: 0x77,
    b: 0x57,
    a: 0xFF,
};
pub const CODEX_COLOR: ColorU = ColorU {
    r: 0x7C,
    g: 0x8C,
    b: 0xF8,
    a: 0xFF,
};
const TREND_HEIGHT: f32 = 84.;
const BAR_HEIGHT: f32 = 6.;
const HEAT_GAP: f32 = 2.;
const HEAT_LABEL_WIDTH: f32 = 28.;
const HEAT_CELL_SIZES: [f32; 4] = [8., 10., 12., 14.];
const LABEL_FONT_SIZE: f32 = 10.;

pub fn agent_color(agent: Agent) -> ColorU {
    match agent {
        Agent::Claude => CLAUDE_COLOR,
        Agent::Codex => CODEX_COLOR,
    }
}

fn with_alpha(color: ColorU, alpha: u8) -> ColorU {
    ColorU { a: alpha, ..color }
}

fn block(color: ColorU, height: f32, radius: f32) -> Box<dyn Element> {
    Container::new(
        ConstrainedBox::new(Empty::new().finish())
            .with_height(height)
            .finish(),
    )
    .with_background_color(color)
    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(radius)))
    .finish()
}

fn small_label(text: impl Into<String>, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    Text::new_inline(text.into(), appearance.ui_font_family(), LABEL_FONT_SIZE)
        .with_color(theme.hint_text_color(theme.background()).into())
        .finish()
}

/// Shows `tooltip` above `child` while the mouse is over it.
pub fn with_tooltip(
    mouse_state: &MouseStateHandle,
    tooltip: String,
    appearance: &Appearance,
    child: impl FnOnce() -> Box<dyn Element>,
) -> Box<dyn Element> {
    Hoverable::new(mouse_state.clone(), |state| {
        let child = child();
        if !state.is_hovered() {
            return child;
        }
        let mut stack = Stack::new();
        stack.add_child(child);
        stack.add_positioned_overlay_child(
            appearance.ui_builder().tool_tip(tooltip).build().finish(),
            OffsetPositioning::offset_from_parent(
                vec2f(0., -6.),
                ParentOffsetBounds::WindowByPosition,
                ParentAnchor::TopMiddle,
                ChildAnchor::BottomMiddle,
            ),
        );
        stack.finish()
    })
    .finish()
}

/// A full-width track with `fraction` of it filled.
pub fn proportion_bar(fraction: f32, color: ColorU, appearance: &Appearance) -> Box<dyn Element> {
    let track = internal_colors::fg_overlay_2(appearance.theme()).into_solid();
    let mut stack = Stack::new();
    stack.add_child(block(track, BAR_HEIGHT, 3.));
    if fraction > 0. {
        stack.add_child(
            Percentage::width(fraction.clamp(0.02, 1.), block(color, BAR_HEIGHT, 3.)).finish(),
        );
    }
    stack.finish()
}

/// Horizontal bar split between segments in proportion to their values.
pub fn split_bar(
    segments: &[(f64, ColorU)],
    height: f32,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let total: f64 = segments.iter().map(|(value, _)| value.max(0.)).sum();
    if total <= 0. {
        return block(
            internal_colors::fg_overlay_2(appearance.theme()).into_solid(),
            height,
            3.,
        );
    }
    let mut row = Flex::row().with_main_axis_size(MainAxisSize::Max);
    for (value, color) in segments.iter().filter(|(value, _)| *value > 0.) {
        row.add_child(Expanded::new((value / total) as f32, block(*color, height, 0.)).finish());
    }
    Container::new(row.finish())
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(3.)))
        .finish()
}

fn trend_tooltip(bar: &TrendBar, range: Range) -> String {
    let when = match range {
        Range::Today => format!(
            "{}–{}",
            format::hour_label(bar.start.hour()),
            format::hour_label((bar.start.hour() + 1) % 24)
        ),
        Range::Week | Range::Month | Range::Quarter => bar.start.format("%a %b %-d").to_string(),
    };
    format!(
        "{when}\nClaude {} · {} tokens\nCodex {} · {} tokens",
        format::money(bar.cost.claude),
        format::tokens(bar.tokens.claude),
        format::money(bar.cost.codex),
        format::tokens(bar.tokens.codex),
    )
}

/// Bars stacked by agent, with the current hour or day at full strength.
pub fn trend_chart(
    bars: &[TrendBar],
    range: Range,
    mouse_states: &[MouseStateHandle],
    appearance: &Appearance,
) -> Box<dyn Element> {
    let max = bars.iter().map(|bar| bar.cost.total()).fold(0., f64::max);
    let token_max = bars.iter().map(|bar| bar.tokens.total()).max().unwrap_or(0);
    let track = internal_colors::fg_overlay_2(appearance.theme()).into_solid();
    let gap = if bars.len() > 40 { 0.5 } else { 1. };

    let mut row = Flex::row()
        .with_main_axis_size(MainAxisSize::Max)
        .with_cross_axis_alignment(CrossAxisAlignment::End);
    for (bar, mouse_state) in bars.iter().zip(mouse_states) {
        // Fall back to token heights when nothing in range has a price.
        let (claude, codex) = if max > 0. {
            (bar.cost.claude / max, bar.cost.codex / max)
        } else if token_max > 0 {
            (
                bar.tokens.claude as f64 / token_max as f64,
                bar.tokens.codex as f64 / token_max as f64,
            )
        } else {
            (0., 0.)
        };
        let alpha = if bar.is_current { 0xFF } else { 0xB0 };
        let bar_element = with_tooltip(mouse_state, trend_tooltip(bar, range), appearance, || {
            let mut column = Flex::column()
                .with_main_axis_size(MainAxisSize::Max)
                .with_main_axis_alignment(MainAxisAlignment::End);
            for (fraction, color) in [(codex, CODEX_COLOR), (claude, CLAUDE_COLOR)] {
                let height = (fraction as f32 * TREND_HEIGHT).round();
                if height >= 1. {
                    column.add_child(block(with_alpha(color, alpha), height, 1.));
                }
            }
            let baseline = if bar.is_current {
                appearance.theme().accent().into_solid()
            } else {
                track
            };
            column.add_child(block(baseline, 2., 1.));
            ConstrainedBox::new(column.finish())
                .with_height(TREND_HEIGHT + 2.)
                .finish()
        });
        row.add_child(
            Expanded::new(
                1.,
                Container::new(bar_element)
                    .with_horizontal_margin(gap)
                    .finish(),
            )
            .finish(),
        );
    }

    let labels = match range {
        Range::Today => vec![
            format::hour_label(0),
            format::hour_label(6),
            format::hour_label(12),
            format::hour_label(18),
            format::hour_label(23),
        ],
        Range::Week | Range::Month | Range::Quarter => {
            let first = bars
                .first()
                .map(|bar| bar.start.format("%b %-d").to_string());
            let middle = bars
                .get(bars.len() / 2)
                .map(|bar| bar.start.format("%b %-d").to_string());
            [first, middle, Some("Today".to_string())]
                .into_iter()
                .flatten()
                .collect()
        }
    };
    let mut axis = Flex::row()
        .with_main_axis_size(MainAxisSize::Max)
        .with_main_axis_alignment(MainAxisAlignment::SpaceBetween);
    for label in labels {
        axis.add_child(small_label(label, appearance));
    }

    Flex::column()
        .with_child(row.finish())
        .with_child(Container::new(axis.finish()).with_margin_top(4.).finish())
        .finish()
}

fn heat_color(level: u8, appearance: &Appearance) -> ColorU {
    let theme = appearance.theme();
    let accent = theme.accent().into_solid();
    match level {
        0 => internal_colors::fg_overlay_2(theme).into_solid(),
        1 => with_alpha(accent, 0x55),
        2 => with_alpha(accent, 0x88),
        3 => with_alpha(accent, 0xBB),
        _ => accent,
    }
}

fn heat_grid(
    weeks: &[[Option<HeatCell>; 7]],
    cell: f32,
    mouse_states: &[MouseStateHandle],
    appearance: &Appearance,
) -> Box<dyn Element> {
    let mut labels = Flex::column();
    for (weekday, label) in ["Mon", "", "Wed", "", "Fri", "", ""]
        .into_iter()
        .enumerate()
    {
        labels.add_child(
            ConstrainedBox::new(small_label(label, appearance))
                .with_width(HEAT_LABEL_WIDTH)
                .with_height(cell)
                .finish(),
        );
        if weekday < 6 {
            labels.add_child(
                ConstrainedBox::new(Empty::new().finish())
                    .with_height(HEAT_GAP)
                    .finish(),
            );
        }
    }
    let mut row = Flex::row().with_child(labels.finish());
    for (week_index, week) in weeks.iter().enumerate() {
        let mut column = Flex::column();
        for (weekday, day) in week.iter().enumerate() {
            let cell_element = match day {
                Some(day) => {
                    let mouse_state = &mouse_states[week_index * 7 + weekday];
                    let tooltip = format!(
                        "{} · {} · {} tokens",
                        day.date.format("%a %b %-d"),
                        format::money(day.cost),
                        format::tokens(day.tokens)
                    );
                    let color = heat_color(day.level, appearance);
                    with_tooltip(mouse_state, tooltip, appearance, || {
                        ConstrainedBox::new(block(color, cell, 2.))
                            .with_width(cell)
                            .finish()
                    })
                }
                None => ConstrainedBox::new(Empty::new().finish())
                    .with_width(cell)
                    .with_height(cell)
                    .finish(),
            };
            column.add_child(
                Container::new(cell_element)
                    .with_margin_bottom(if weekday < 6 { HEAT_GAP } else { 0. })
                    .finish(),
            );
        }
        row.add_child(
            Container::new(column.finish())
                .with_margin_left(HEAT_GAP)
                .finish(),
        );
    }
    row.finish()
}

fn heat_width(cell: f32, weeks: usize) -> f32 {
    HEAT_LABEL_WIDTH + weeks as f32 * (cell + HEAT_GAP)
}

/// The 13-week heatmap; the cell size follows the available width within 8 to 14 px.
pub fn heatmap(
    weeks: &[[Option<HeatCell>; 7]],
    mouse_states: &[MouseStateHandle],
    appearance: &Appearance,
) -> Box<dyn Element> {
    let [smallest, small, medium, large] = HEAT_CELL_SIZES;
    SizeConstraintSwitch::new(
        heat_grid(weeks, large, mouse_states, appearance),
        [
            (
                SizeConstraintCondition::WidthLessThan(heat_width(small, weeks.len())),
                heat_grid(weeks, smallest, mouse_states, appearance),
            ),
            (
                SizeConstraintCondition::WidthLessThan(heat_width(medium, weeks.len())),
                heat_grid(weeks, small, mouse_states, appearance),
            ),
            (
                SizeConstraintCondition::WidthLessThan(heat_width(large, weeks.len())),
                heat_grid(weeks, medium, mouse_states, appearance),
            ),
        ],
    )
    .finish()
}
