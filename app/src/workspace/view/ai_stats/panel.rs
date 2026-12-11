//! The AI stats content of the right panel: a header with range and refresh controls, then a
//! scrolling column of cards.

use std::path::PathBuf;
use std::time::Duration;

use chrono::Local;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::icons;
use warp_core::ui::theme::color::internal_colors;
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::elements::new_scrollable::{NewScrollable, SingleAxisConfig};
use warpui::elements::{
    Align, ClippedScrollStateHandle, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment,
    Fill, Flex, Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement,
    Radius, Shrinkable, Text,
};
use warpui::fonts::{Properties, Weight};
use warpui::platform::Cursor;
use warpui::ui_components::components::UiComponent;
use warpui::{
    AppContext, Element, Entity, ModelHandle, SingletonEntity, TypedActionView, View, ViewContext,
};

use super::aggregate::{HEATMAP_WEEKS, Range};
use super::cards::{self, CardContext};
use super::model::{AiStatsModel, AiStatsModelEvent, IndexPhase};
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::ui_components::buttons::icon_button_with_color;
use crate::workspace::WorkspaceAction;

/// Re-renders relative times ("Updated 12 s ago") while visible.
const TICK_INTERVAL: Duration = Duration::from_secs(5);
const MAX_TREND_BARS: usize = 91;
const TOP_ROWS: usize = 6;
const RECENT_SESSIONS: usize = 8;

#[derive(Clone, Debug)]
pub enum AiStatsPanelAction {
    SetRange(Range),
    Refresh,
    /// Opens a terminal tab in this working directory.
    OpenProject(String),
}

pub enum AiStatsPanelEvent {
    OpenDirectory(PathBuf),
}

pub struct MouseStates {
    pub close: MouseStateHandle,
    pub refresh: MouseStateHandle,
    pub ranges: [MouseStateHandle; 4],
    pub unpriced: MouseStateHandle,
    pub trend_bars: Vec<MouseStateHandle>,
    pub heat_cells: Vec<MouseStateHandle>,
    pub model_rows: Vec<MouseStateHandle>,
    pub project_rows: Vec<MouseStateHandle>,
    pub session_rows: Vec<MouseStateHandle>,
}

impl Default for MouseStates {
    fn default() -> Self {
        let handles = |count| (0..count).map(|_| MouseStateHandle::default()).collect();
        Self {
            close: Default::default(),
            refresh: Default::default(),
            ranges: Default::default(),
            unpriced: Default::default(),
            trend_bars: handles(MAX_TREND_BARS),
            heat_cells: handles(HEATMAP_WEEKS * 7),
            model_rows: handles(TOP_ROWS),
            project_rows: handles(TOP_ROWS),
            session_rows: handles(RECENT_SESSIONS),
        }
    }
}

pub struct AiStatsPanelView {
    model: ModelHandle<AiStatsModel>,
    is_visible: bool,
    tick: Option<SpawnedFutureHandle>,
    scroll_state: ClippedScrollStateHandle,
    mouse_states: MouseStates,
}

impl AiStatsPanelView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let model = if ctx.has_singleton_model::<AiStatsModel>() {
            AiStatsModel::handle(ctx)
        } else {
            ctx.add_singleton_model(AiStatsModel::new)
        };
        ctx.subscribe_to_model(&model, |_, _, event, ctx| match event {
            AiStatsModelEvent::Changed => ctx.notify(),
        });
        Self {
            model,
            is_visible: false,
            tick: None,
            scroll_state: Default::default(),
            mouse_states: MouseStates::default(),
        }
    }

    /// Starts or stops this panel's share of log polling.
    pub fn set_visible(&mut self, is_visible: bool, ctx: &mut ViewContext<Self>) {
        if self.is_visible == is_visible {
            return;
        }
        self.is_visible = is_visible;
        let view_id = ctx.view_id();
        self.model.update(ctx, |model, ctx| {
            model.set_panel_visible(view_id, is_visible, ctx);
        });
        if is_visible {
            self.schedule_tick(ctx);
        } else if let Some(tick) = self.tick.take() {
            tick.abort();
        }
    }

    fn schedule_tick(&mut self, ctx: &mut ViewContext<Self>) {
        self.tick = Some(ctx.spawn(Timer::after(TICK_INTERVAL), |me, _, ctx| {
            if me.is_visible {
                ctx.notify();
                me.schedule_tick(ctx);
            }
        }));
    }

    fn render_header(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let title = Text::new_inline("AI stats".to_string(), appearance.ui_font_family(), 12.)
            .with_style(Properties::default().weight(Weight::Bold))
            .with_color(theme.sub_text_color(theme.background()).into())
            .finish();
        let icon_button = |icon, mouse_state: &MouseStateHandle, tooltip: &str| {
            let tooltip = appearance
                .ui_builder()
                .tool_tip(tooltip.to_string())
                .build()
                .finish();
            icon_button_with_color(
                appearance,
                icon,
                false,
                mouse_state.clone(),
                theme.sub_text_color(theme.background()),
            )
            .with_tooltip(move || tooltip)
        };
        let refresh = icon_button(icons::Icon::Refresh, &self.mouse_states.refresh, "Refresh")
            .build()
            .on_click(|ctx, _, _| ctx.dispatch_typed_action(AiStatsPanelAction::Refresh))
            .with_cursor(Cursor::PointingHand)
            .finish();
        let close = icon_button(icons::Icon::X, &self.mouse_states.close, "Close panel")
            .build()
            .on_click(|ctx, _, _| ctx.dispatch_typed_action(WorkspaceAction::ToggleAiStatsPanel))
            .with_cursor(Cursor::PointingHand)
            .finish();

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(Shrinkable::new(1., title).finish())
                    .with_child(
                        Flex::row()
                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                            .with_child(refresh)
                            .with_child(close)
                            .finish(),
                    )
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(16.)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    fn render_range_picker(&self, selected: Range, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let mut row = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        for (range, mouse_state) in Range::ALL.into_iter().zip(&self.mouse_states.ranges) {
            let is_selected = range == selected;
            let segment = Hoverable::new(mouse_state.clone(), |state| {
                let background = if is_selected {
                    internal_colors::fg_overlay_3(theme).into()
                } else if state.is_hovered() {
                    internal_colors::fg_overlay_2(theme).into()
                } else {
                    Fill::None
                };
                let color = if is_selected {
                    theme.main_text_color(theme.background())
                } else {
                    theme.sub_text_color(theme.background())
                };
                Container::new(
                    Text::new_inline(range.label().to_string(), appearance.ui_font_family(), 11.)
                        .with_style(Properties::default().weight(Weight::Semibold))
                        .with_color(color.into())
                        .finish(),
                )
                .with_horizontal_padding(10.)
                .with_vertical_padding(3.)
                .with_background(background)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(5.)))
                .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(AiStatsPanelAction::SetRange(range))
            })
            .finish();
            row.add_child(segment);
        }
        Container::new(row.finish())
            .with_uniform_padding(2.)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(7.)))
            .finish()
    }

    fn status_text(&self, app: &AppContext) -> String {
        let model = self.model.as_ref(app);
        match model.phase() {
            IndexPhase::Indexing { done, total } if total > 0 => format!(
                "Indexing logs… {} / {} files",
                super::format::thousands(done as u64),
                super::format::thousands(total as u64)
            ),
            IndexPhase::Idle | IndexPhase::Scanning | IndexPhase::Indexing { .. } => {
                "Scanning logs…".to_string()
            }
            IndexPhase::Ready => match model.last_updated() {
                Some(updated) => format!(
                    "Updated {}",
                    super::format::ago(updated.elapsed().as_secs() as i64)
                ),
                None => String::new(),
            },
        }
    }

    fn render_message(&self, message: &str, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        Container::new(
            Align::new(
                Text::new(
                    message.to_string(),
                    appearance.ui_font_family(),
                    appearance.ui_font_size(),
                )
                .with_color(theme.sub_text_color(theme.background()).into())
                .finish(),
            )
            .finish(),
        )
        .with_uniform_padding(16.)
        .finish()
    }

    fn render_body(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let model = self.model.as_ref(app);

        let status = Text::new_inline(self.status_text(app), appearance.ui_font_family(), 11.)
            .with_color(theme.hint_text_color(theme.background()).into())
            .finish();
        let controls = Container::new(
            Flex::row()
                .with_main_axis_size(MainAxisSize::Max)
                .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(self.render_range_picker(model.range(), appearance))
                .with_child(Shrinkable::new(1., Align::new(status).right().finish()).finish())
                .finish(),
        )
        .with_margin_bottom(cards::CARD_GAP)
        .finish();

        let mut column = Flex::column().with_child(controls);
        let Some(stats) = model.stats() else {
            return Flex::column()
                .with_child(
                    Container::new(column.finish())
                        .with_uniform_padding(12.)
                        .finish(),
                )
                .finish();
        };
        if !stats.has_data && model.phase() == IndexPhase::Ready {
            column.add_child(self.render_message(
                "No Claude Code or Codex logs found. Usage appears here once \
                 ~/.claude/projects or ~/.codex/sessions has session logs.",
                appearance,
            ));
        } else {
            let ctx = CardContext {
                appearance,
                stats,
                mouse: &self.mouse_states,
                claude_limits: model.claude_limits(),
                now: Local::now().timestamp(),
            };
            column.add_child(cards::limits_card(&ctx));
            column.add_child(cards::spending_card(&ctx));
            column.add_child(cards::now_card(&ctx));
            column.add_child(cards::trend_card(&ctx));
            column.add_child(cards::models_and_projects(&ctx));
            column.add_child(cards::activity_card(&ctx));
            column.add_child(cards::breakdown_card(&ctx));
            column.add_child(cards::sessions_card(&ctx));
        }
        let skipped = model.skipped_files();
        if skipped > 0 {
            column.add_child(
                Text::new_inline(
                    format!(
                        "{skipped} file{} skipped",
                        if skipped == 1 { "" } else { "s" }
                    ),
                    appearance.ui_font_family(),
                    11.,
                )
                .with_color(theme.hint_text_color(theme.background()).into())
                .finish(),
            );
        }

        NewScrollable::vertical(
            SingleAxisConfig::Clipped {
                handle: self.scroll_state.clone(),
                child: Container::new(column.finish())
                    .with_uniform_padding(12.)
                    .finish(),
            },
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            Fill::None,
        )
        .finish()
    }
}

impl Entity for AiStatsPanelView {
    type Event = AiStatsPanelEvent;
}

impl View for AiStatsPanelView {
    fn ui_name() -> &'static str {
        "AiStatsPanelView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        Flex::column()
            .with_child(self.render_header(appearance))
            .with_child(Shrinkable::new(1., self.render_body(app)).finish())
            .finish()
    }

    fn on_window_closed(&mut self, ctx: &mut ViewContext<Self>) {
        self.set_visible(false, ctx);
    }
}

impl TypedActionView for AiStatsPanelView {
    type Action = AiStatsPanelAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AiStatsPanelAction::SetRange(range) => {
                let range = *range;
                self.model
                    .update(ctx, |model, ctx| model.set_range(range, ctx));
            }
            AiStatsPanelAction::Refresh => {
                self.model.update(ctx, |model, ctx| model.refresh(ctx));
            }
            AiStatsPanelAction::OpenProject(path) => {
                let path = PathBuf::from(path);
                if path.is_dir() {
                    ctx.emit(AiStatsPanelEvent::OpenDirectory(path));
                }
            }
        }
    }
}
