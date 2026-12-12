//! The Linear content of the right panel: sign-in setup, then a filterable list of the user's
//! open issues.

use std::time::Duration;

use chrono::{DateTime, Datelike as _, Local};
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::icons;
use warp_core::ui::theme::color::internal_colors;
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::elements::new_scrollable::{NewScrollable, SingleAxisConfig};
use warpui::elements::{
    Align, ChildAnchor, ClippedScrollStateHandle, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, Empty, Fill, Flex, Hoverable, MainAxisAlignment, MainAxisSize,
    MouseStateHandle, OffsetPositioning, ParentAnchor, ParentElement, ParentOffsetBounds, Radius,
    Shrinkable, SizeConstraintCondition, SizeConstraintSwitch, Stack, Text, Wrap,
};
use warpui::fonts::{Properties, Weight};
use warpui::platform::Cursor;
use warpui::text_layout::ClipConfig;
use warpui::ui_components::button::Button;
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use warpui::{
    AppContext, Element, Entity, ModelHandle, SingletonEntity, TypedActionView, View, ViewContext,
    ViewHandle,
};

use super::issues::{Issue, MAX_ISSUES};
use super::list::{self, FilterKind, Filters, SortOrder};
use super::model::{AuthPhase, LinearModel, LinearModelEvent, LoadPhase};
use super::oauth;
use crate::editor::{EditorView, Event as EditorEvent, SingleLineEditorOptions, TextOptions};
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::ui_components::buttons::icon_button_with_color;
use crate::workspace::WorkspaceAction;

/// Re-renders "Updated 12 s ago" while visible.
const TICK_INTERVAL: Duration = Duration::from_secs(10);
const MAX_FILTER_OPTIONS: usize = 40;
const STATE_DOT_SIZE: f32 = 8.;
const ROW_FONT_SIZE: f32 = 12.;
const CHIP_FONT_SIZE: f32 = 10.;
/// Below this row width the "Created" time is dropped so the chips keep room.
const DROP_CREATED_BELOW_WIDTH: f32 = 340.;

#[derive(Clone, Debug)]
pub enum LinearPanelAction {
    SignIn,
    CancelSignIn,
    SignOut,
    Refresh,
    ToggleMenu(Menu),
    SetFilter(FilterKind, Option<String>),
    SetSort(SortOrder),
    InsertId(String),
    OpenIssue(String),
}

/// The inline option list open under the controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Filter(FilterKind),
    Sort,
}

pub enum LinearPanelEvent {
    /// Text to put at the cursor of the active tab's chat.
    InsertText(String),
}

struct MouseStates {
    close: MouseStateHandle,
    refresh: MouseStateHandle,
    sign_out: MouseStateHandle,
    sign_in: MouseStateHandle,
    cancel: MouseStateHandle,
    retry: MouseStateHandle,
    filter_chips: [MouseStateHandle; 4],
    sort_chip: MouseStateHandle,
    sort_options: [MouseStateHandle; 5],
    /// The "All" entry, then one per option.
    filter_options: Vec<MouseStateHandle>,
    rows: Vec<MouseStateHandle>,
    open_buttons: Vec<MouseStateHandle>,
    updated_times: Vec<MouseStateHandle>,
    created_times: Vec<MouseStateHandle>,
}

impl Default for MouseStates {
    fn default() -> Self {
        let handles = |count| (0..count).map(|_| MouseStateHandle::default()).collect();
        Self {
            close: Default::default(),
            refresh: Default::default(),
            sign_out: Default::default(),
            sign_in: Default::default(),
            cancel: Default::default(),
            retry: Default::default(),
            filter_chips: Default::default(),
            sort_chip: Default::default(),
            sort_options: Default::default(),
            filter_options: handles(MAX_FILTER_OPTIONS + 1),
            rows: handles(MAX_ISSUES),
            open_buttons: handles(MAX_ISSUES),
            updated_times: handles(MAX_ISSUES),
            created_times: handles(MAX_ISSUES),
        }
    }
}

pub struct LinearPanelView {
    model: ModelHandle<LinearModel>,
    search_editor: ViewHandle<EditorView>,
    filters: Filters,
    open_menu: Option<Menu>,
    is_visible: bool,
    tick: Option<SpawnedFutureHandle>,
    scroll_state: ClippedScrollStateHandle,
    mouse_states: MouseStates,
}

fn search_editor(ctx: &mut ViewContext<LinearPanelView>) -> ViewHandle<EditorView> {
    ctx.add_view(|ctx| {
        let font_size = Appearance::as_ref(ctx).ui_font_size();
        let mut editor = EditorView::single_line(
            SingleLineEditorOptions {
                text: TextOptions {
                    font_size_override: Some(font_size),
                    ..Default::default()
                },
                ..Default::default()
            },
            ctx,
        );
        editor.set_placeholder_text("Search by ID or title", ctx);
        editor
    })
}

impl LinearPanelView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let model = if ctx.has_singleton_model::<LinearModel>() {
            LinearModel::handle(ctx)
        } else {
            ctx.add_singleton_model(LinearModel::new)
        };
        ctx.subscribe_to_model(&model, |_, _, event, ctx| match event {
            LinearModelEvent::Changed => ctx.notify(),
        });

        let search_editor = search_editor(ctx);
        ctx.subscribe_to_view(&search_editor, |me, editor, event, ctx| {
            if let EditorEvent::Edited(_) = event {
                me.filters.search = editor.as_ref(ctx).buffer_text(ctx);
                ctx.notify();
            }
        });

        Self {
            model,
            search_editor,
            filters: Filters::default(),
            open_menu: None,
            is_visible: false,
            tick: None,
            scroll_state: Default::default(),
            mouse_states: MouseStates::default(),
        }
    }

    /// Starts or stops this panel's share of issue polling.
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

    fn header_icon_button(
        &self,
        icon: icons::Icon,
        tooltip: &str,
        mouse_state: &MouseStateHandle,
        on_click: impl Fn(&mut warpui::EventContext) + 'static,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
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
        .build()
        .on_click(move |ctx, _, _| on_click(ctx))
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn render_header(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let model = self.model.as_ref(app);
        let mut left = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_main_axis_size(MainAxisSize::Max)
            .with_child(
                Text::new_inline("Linear".to_string(), appearance.ui_font_family(), 12.)
                    .with_style(Properties::default().weight(Weight::Bold))
                    .with_color(theme.sub_text_color(theme.background()).into())
                    .finish(),
            );
        let viewer = model
            .snapshot()
            .filter(|_| *model.auth() == AuthPhase::SignedIn)
            .and_then(|snapshot| snapshot.viewer.clone());
        if let Some(viewer) = viewer {
            left.add_child(
                Shrinkable::new(
                    1.,
                    Container::new(
                        Text::new_inline(viewer, appearance.ui_font_family(), 11.)
                            .with_color(theme.hint_text_color(theme.background()).into())
                            .with_clip(ClipConfig::ellipsis())
                            .finish(),
                    )
                    .with_margin_left(8.)
                    .finish(),
                )
                .finish(),
            );
        }

        let mut right = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        if *model.auth() == AuthPhase::SignedIn {
            right.add_child(self.header_icon_button(
                icons::Icon::Refresh,
                "Refresh",
                &self.mouse_states.refresh,
                |ctx| ctx.dispatch_typed_action(LinearPanelAction::Refresh),
                appearance,
            ));
            right.add_child(self.header_icon_button(
                icons::Icon::LogOut,
                "Sign out of Linear",
                &self.mouse_states.sign_out,
                |ctx| ctx.dispatch_typed_action(LinearPanelAction::SignOut),
                appearance,
            ));
        }
        right.add_child(self.header_icon_button(
            icons::Icon::X,
            "Close panel",
            &self.mouse_states.close,
            |ctx| ctx.dispatch_typed_action(WorkspaceAction::ToggleLinearPanel),
            appearance,
        ));

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(Shrinkable::new(1., left.finish()).finish())
                    .with_child(right.finish())
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(16.)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    /// A labelled pill button, styled like the iMirror panel's header buttons.
    fn render_pill_button(
        &self,
        label: &'static str,
        primary: bool,
        mouse_state: &MouseStateHandle,
        action: LinearPanelAction,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let (background, hover_background, border, content_color) = if primary {
            let accent = theme.accent();
            (
                accent,
                theme.accent_button_color(),
                accent,
                theme.main_text_color(accent),
            )
        } else {
            (
                internal_colors::fg_overlay_2(theme),
                internal_colors::fg_overlay_3(theme),
                internal_colors::fg_overlay_3(theme),
                theme.main_text_color(theme.background()),
            )
        };
        let content = Text::new_inline(label.to_string(), appearance.ui_font_family(), 12.)
            .with_style(Properties::default().weight(Weight::Semibold))
            .with_color(content_color.into())
            .finish();
        let default_styles = UiComponentStyles {
            height: Some(26.),
            border_radius: Some(CornerRadius::with_all(Radius::Pixels(7.))),
            border_width: Some(1.),
            border_color: Some(border.into()),
            background: Some(background.into()),
            padding: Some(Coords {
                top: 0.,
                bottom: 0.,
                left: 10.,
                right: 10.,
            }),
            ..Default::default()
        };
        let hover_styles = UiComponentStyles {
            background: Some(hover_background.into()),
            ..default_styles
        };
        Container::new(
            Button::new(
                mouse_state.clone(),
                default_styles,
                Some(hover_styles),
                Some(hover_styles),
                None,
            )
            .with_custom_label(content)
            .build()
            .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
            .with_cursor(Cursor::PointingHand)
            .finish(),
        )
        .with_margin_right(6.)
        .finish()
    }

    fn render_text(
        &self,
        text: String,
        color: ColorU,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        Text::new(text, appearance.ui_font_family(), appearance.ui_font_size())
            .with_color(color)
            .finish()
    }

    fn render_message(
        &self,
        message: String,
        button: Option<Box<dyn Element>>,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let mut column = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(self.render_text(
                message,
                theme.sub_text_color(theme.background()).into(),
                appearance,
            ));
        if let Some(button) = button {
            column.add_child(Container::new(button).with_margin_top(10.).finish());
        }
        Container::new(Align::new(column.finish()).finish())
            .with_uniform_padding(16.)
            .finish()
    }

    fn render_connect(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let mut column = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(self.render_pill_button(
                "Connect Linear",
                true,
                &self.mouse_states.sign_in,
                LinearPanelAction::SignIn,
                appearance,
            ))
            .with_child(
                Container::new(self.render_text(
                    "Opens Linear in your browser so you can log in.".to_string(),
                    theme.sub_text_color(theme.background()).into(),
                    appearance,
                ))
                .with_margin_top(10.)
                .finish(),
            );
        if let Some(error) = self.model.as_ref(app).auth_error() {
            column.add_child(
                Container::new(self.render_text(
                    error.to_string(),
                    theme.ui_error_color(),
                    appearance,
                ))
                .with_margin_top(10.)
                .finish(),
            );
        }
        Container::new(Align::new(column.finish()).finish())
            .with_uniform_padding(16.)
            .finish()
    }

    fn render_signing_in(&self, appearance: &Appearance) -> Box<dyn Element> {
        self.render_message(
            format!(
                "Log in to Linear in your browser. Warp is waiting on port {} for up to 5 \
                 minutes.",
                oauth::CALLBACK_PORT
            ),
            Some(self.render_pill_button(
                "Cancel",
                false,
                &self.mouse_states.cancel,
                LinearPanelAction::CancelSignIn,
                appearance,
            )),
            appearance,
        )
    }

    /// A chip that opens an inline option list. `active` marks a non-default selection.
    #[allow(clippy::too_many_arguments)]
    fn render_menu_chip(
        &self,
        label: String,
        active: bool,
        is_open: bool,
        mouse_state: &MouseStateHandle,
        menu: Menu,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        Container::new(
            Hoverable::new(mouse_state.clone(), move |state| {
                let background = if active || is_open {
                    internal_colors::fg_overlay_3(theme)
                } else if state.is_hovered() {
                    internal_colors::fg_overlay_2(theme)
                } else {
                    internal_colors::fg_overlay_1(theme)
                };
                let color = if active {
                    theme.main_text_color(theme.background())
                } else {
                    theme.sub_text_color(theme.background())
                };
                Container::new(
                    Text::new_inline(label, appearance.ui_font_family(), 11.)
                        .with_style(Properties::default().weight(Weight::Semibold))
                        .with_color(color.into())
                        .with_clip(ClipConfig::ellipsis())
                        .finish(),
                )
                .with_horizontal_padding(8.)
                .with_vertical_padding(3.)
                .with_background(background)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(5.)))
                .finish()
            })
            .with_cursor(Cursor::PointingHand)
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(LinearPanelAction::ToggleMenu(menu))
            })
            .finish(),
        )
        .with_margin_right(6.)
        .finish()
    }

    fn render_filter_chip(
        &self,
        kind: FilterKind,
        index: usize,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let selected = self.filters.get(kind);
        let label = match selected {
            Some(value) => format!("{}: {value} ▾", kind.label()),
            None => format!("{} ▾", kind.label()),
        };
        self.render_menu_chip(
            label,
            selected.is_some(),
            self.open_menu == Some(Menu::Filter(kind)),
            &self.mouse_states.filter_chips[index],
            Menu::Filter(kind),
            appearance,
        )
    }

    fn render_sort_chip(&self, appearance: &Appearance) -> Box<dyn Element> {
        let sort = self.filters.sort;
        self.render_menu_chip(
            format!("Sort: {} ▾", sort.label()),
            sort != SortOrder::default(),
            self.open_menu == Some(Menu::Sort),
            &self.mouse_states.sort_chip,
            Menu::Sort,
            appearance,
        )
    }

    /// An inline option list; each entry is its text, whether it is selected, and its action.
    fn render_menu(
        &self,
        entries: Vec<(String, bool, LinearPanelAction)>,
        mouse_states: &[MouseStateHandle],
        footer: Option<String>,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let mut menu = Flex::column();
        for ((text, is_selected, action), mouse_state) in entries.into_iter().zip(mouse_states) {
            menu.add_child(
                Hoverable::new(mouse_state.clone(), move |state| {
                    let background = if state.is_hovered() {
                        internal_colors::fg_overlay_2(theme).into()
                    } else {
                        Fill::None
                    };
                    let color = if is_selected {
                        theme.accent()
                    } else {
                        theme.main_text_color(theme.background())
                    };
                    Container::new(
                        Text::new_inline(text, appearance.ui_font_family(), 12.)
                            .with_color(color.into())
                            .with_clip(ClipConfig::ellipsis())
                            .finish(),
                    )
                    .with_horizontal_padding(8.)
                    .with_vertical_padding(4.)
                    .with_background(background)
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
                    .finish()
                })
                .with_cursor(Cursor::PointingHand)
                .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
                .finish(),
            );
        }
        if let Some(footer) = footer {
            menu.add_child(
                Container::new(
                    Text::new_inline(footer, appearance.ui_font_family(), 11.)
                        .with_color(theme.hint_text_color(theme.background()).into())
                        .finish(),
                )
                .with_horizontal_padding(8.)
                .with_vertical_padding(4.)
                .finish(),
            );
        }
        Container::new(menu.finish())
            .with_uniform_padding(4.)
            .with_margin_top(6.)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .finish()
    }

    fn render_filter_menu(
        &self,
        kind: FilterKind,
        issues: &[Issue],
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let selected = self.filters.get(kind);
        let options = list::filter_options(issues, kind);
        let entries = std::iter::once(None)
            .chain(options.iter().take(MAX_FILTER_OPTIONS).map(Some))
            .map(|option| {
                let text = option
                    .cloned()
                    .unwrap_or_else(|| format!("All {}", kind.label().to_lowercase()));
                let is_selected = option.map(String::as_str) == selected;
                let action = LinearPanelAction::SetFilter(kind, option.cloned());
                (text, is_selected, action)
            })
            .collect();
        let footer = (options.len() > MAX_FILTER_OPTIONS)
            .then(|| format!("{} more not shown", options.len() - MAX_FILTER_OPTIONS));
        self.render_menu(
            entries,
            &self.mouse_states.filter_options,
            footer,
            appearance,
        )
    }

    fn render_sort_menu(&self, appearance: &Appearance) -> Box<dyn Element> {
        let entries = SortOrder::ALL
            .into_iter()
            .map(|sort| {
                (
                    sort.label().to_string(),
                    sort == self.filters.sort,
                    LinearPanelAction::SetSort(sort),
                )
            })
            .collect();
        self.render_menu(entries, &self.mouse_states.sort_options, None, appearance)
    }

    fn render_controls(&self, issues: &[Issue], appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let search = appearance
            .ui_builder()
            .text_input(self.search_editor.clone())
            .with_style(UiComponentStyles {
                padding: Some(Coords {
                    top: 5.,
                    bottom: 5.,
                    left: 10.,
                    right: 10.,
                }),
                background: Some(theme.surface_2().into()),
                ..Default::default()
            })
            .build()
            .finish();
        let mut chips = Wrap::row().with_run_spacing(6.);
        for (index, kind) in FilterKind::ALL.into_iter().enumerate() {
            chips.add_child(self.render_filter_chip(kind, index, appearance));
        }
        chips.add_child(self.render_sort_chip(appearance));
        let mut column = Flex::column()
            .with_child(search)
            .with_child(Container::new(chips.finish()).with_margin_top(8.).finish());
        match self.open_menu {
            Some(Menu::Filter(kind)) => {
                column.add_child(self.render_filter_menu(kind, issues, appearance));
            }
            Some(Menu::Sort) => column.add_child(self.render_sort_menu(appearance)),
            None => {}
        }
        Container::new(column.finish())
            .with_horizontal_padding(12.)
            .with_vertical_padding(8.)
            .finish()
    }

    fn render_chip(
        &self,
        text: &str,
        dot: Option<ColorU>,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let mut row = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        if let Some(color) = dot {
            row.add_child(
                Container::new(dot_element(color, 6.))
                    .with_margin_right(4.)
                    .finish(),
            );
        }
        row.add_child(
            Text::new_inline(
                text.to_string(),
                appearance.ui_font_family(),
                CHIP_FONT_SIZE,
            )
            .with_color(theme.sub_text_color(theme.background()).into())
            .finish(),
        );
        Container::new(row.finish())
            .with_horizontal_padding(5.)
            .with_vertical_padding(1.)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
            .with_margin_right(4.)
            .finish()
    }

    fn render_row(
        &self,
        issue: &Issue,
        index: usize,
        now: DateTime<Local>,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let main_text = theme.main_text_color(theme.background());
        let sub_text = theme.sub_text_color(theme.background());
        let priority_color: ColorU = if issue.priority == 1 {
            theme.ui_error_color()
        } else {
            sub_text.into()
        };
        let state_color = issue
            .state
            .color
            .as_deref()
            .and_then(list::parse_hex_color)
            .or_else(|| list::state_type_color(&issue.state.kind))
            .unwrap_or(sub_text.into());

        let title_line = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                ConstrainedBox::new(
                    Text::new_inline(
                        list::priority_glyph(issue.priority).to_string(),
                        appearance.ui_font_family(),
                        10.,
                    )
                    .with_style(Properties::default().weight(Weight::Bold))
                    .with_color(priority_color)
                    .finish(),
                )
                .with_width(24.)
                .finish(),
            )
            .with_child(
                Container::new(dot_element(state_color, STATE_DOT_SIZE))
                    .with_margin_right(6.)
                    .finish(),
            )
            .with_child(
                Container::new(
                    Text::new_inline(
                        issue.identifier.clone(),
                        appearance.monospace_font_family(),
                        ROW_FONT_SIZE,
                    )
                    .with_color(sub_text.into())
                    .finish(),
                )
                .with_margin_right(8.)
                .finish(),
            )
            .with_child(
                Shrinkable::new(
                    1.,
                    Text::new_inline(
                        issue.title.clone(),
                        appearance.ui_font_family(),
                        ROW_FONT_SIZE,
                    )
                    .with_color(main_text.into())
                    .with_clip(ClipConfig::ellipsis())
                    .finish(),
                )
                .finish(),
            )
            .finish();

        let this_year = now.year();
        let build_chips = || {
            let mut meta = Wrap::row().with_run_spacing(3.);
            if issue.priority != 0 {
                meta.add_child(self.render_chip(
                    list::priority_label(issue.priority),
                    None,
                    appearance,
                ));
            }
            if !issue.state.name.is_empty() {
                meta.add_child(self.render_chip(&issue.state.name, None, appearance));
            }
            meta.add_child(self.render_chip(&issue.team.key, None, appearance));
            if let Some(project) = &issue.project {
                meta.add_child(self.render_chip(project, None, appearance));
            }
            for label in &issue.labels {
                meta.add_child(self.render_chip(
                    &label.name,
                    label.color.as_deref().and_then(list::parse_hex_color),
                    appearance,
                ));
            }
            if let Some(due) = issue
                .due_date
                .as_deref()
                .and_then(|due| list::due_label(due, this_year))
            {
                meta.add_child(
                    Text::new_inline(due, appearance.ui_font_family(), CHIP_FONT_SIZE)
                        .with_color(theme.hint_text_color(theme.background()).into())
                        .finish(),
                );
            }
            meta.finish()
        };
        let meta_line = |show_created: bool| {
            let mut times = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
            let updated = self.render_time(
                "Updated",
                issue.updated_at,
                now,
                &self.mouse_states.updated_times[index],
                appearance,
            );
            let created = show_created
                .then(|| {
                    self.render_time(
                        "Created",
                        issue.created_at,
                        now,
                        &self.mouse_states.created_times[index],
                        appearance,
                    )
                })
                .flatten();
            let has_updated = updated.is_some();
            if let Some(updated) = updated {
                times.add_child(updated);
            }
            if let Some(created) = created {
                if has_updated {
                    times.add_child(self.render_muted(" · ".to_string(), appearance));
                }
                times.add_child(created);
            }
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Start)
                .with_child(Shrinkable::new(1., build_chips()).finish())
                .with_child(Container::new(times.finish()).with_margin_left(8.).finish())
                .finish()
        };
        let meta = SizeConstraintSwitch::new(
            meta_line(true),
            [(
                SizeConstraintCondition::WidthLessThan(DROP_CREATED_BELOW_WIDTH),
                meta_line(false),
            )],
        )
        .finish();

        let identifier = issue.identifier.clone();
        let content = Flex::column()
            .with_child(title_line)
            .with_child(
                Container::new(meta)
                    .with_margin_left(24.)
                    .with_margin_top(4.)
                    .finish(),
            )
            .finish();
        let row = Hoverable::new(self.mouse_states.rows[index].clone(), move |state| {
            let background = if state.is_hovered() {
                internal_colors::fg_overlay_2(theme).into()
            } else {
                Fill::None
            };
            Container::new(content)
                .with_horizontal_padding(6.)
                .with_vertical_padding(6.)
                .with_background(background)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
                .finish()
        })
        .with_cursor(Cursor::PointingHand)
        .on_click(move |ctx, _, _| {
            ctx.dispatch_typed_action(LinearPanelAction::InsertId(identifier.clone()))
        })
        .finish();

        let url = issue.url.clone();
        let open = self.header_icon_button(
            icons::Icon::LinkExternal,
            "Open in Linear",
            &self.mouse_states.open_buttons[index],
            move |ctx| ctx.dispatch_typed_action(LinearPanelAction::OpenIssue(url.clone())),
            appearance,
        );
        Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(Shrinkable::new(1., row).finish())
            .with_child(open)
            .finish()
    }

    fn render_muted(&self, text: String, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        Text::new_inline(text, appearance.ui_font_family(), CHIP_FONT_SIZE)
            .with_color(theme.hint_text_color(theme.background()).into())
            .finish()
    }

    /// "Updated 2h ago" in muted text, with the full local time in a tooltip. `None` when the
    /// issue has no such timestamp.
    fn render_time(
        &self,
        label: &str,
        timestamp: i64,
        now: DateTime<Local>,
        mouse_state: &MouseStateHandle,
        appearance: &Appearance,
    ) -> Option<Box<dyn Element>> {
        let relative = list::relative_time(timestamp, now)?;
        let text = format!("{label} {relative}");
        let tooltip = format!("{label} {}", list::full_time(timestamp)?);
        let element = self.render_muted(text, appearance);
        Some(
            Hoverable::new(mouse_state.clone(), move |state| {
                if !state.is_hovered() {
                    return element;
                }
                let mut stack = Stack::new();
                stack.add_child(element);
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
            .finish(),
        )
    }

    fn render_signed_in(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let model = self.model.as_ref(app);
        let issues: &[Issue] = model
            .snapshot()
            .map_or(&[], |snapshot| snapshot.issues.as_slice());

        let mut column = Flex::column().with_child(self.render_controls(issues, appearance));
        let retry = || {
            Some(self.render_pill_button(
                "Retry",
                false,
                &self.mouse_states.retry,
                LinearPanelAction::Refresh,
                appearance,
            ))
        };
        let body = match (model.snapshot(), model.load()) {
            (None, LoadPhase::Failed(message)) => {
                self.render_message(message.clone(), retry(), appearance)
            }
            (None, LoadPhase::Idle | LoadPhase::Loading | LoadPhase::Loaded) => {
                self.render_message("Loading your issues…".to_string(), None, appearance)
            }
            (Some(snapshot), load) => {
                let visible = list::visible_issues(&snapshot.issues, &self.filters);
                let mut list_column = Flex::column();
                if let LoadPhase::Failed(message) = load {
                    list_column.add_child(
                        Container::new(self.render_text(
                            format!("Couldn't refresh: {message}"),
                            theme.ui_error_color(),
                            appearance,
                        ))
                        .with_margin_bottom(8.)
                        .finish(),
                    );
                }
                if snapshot.issues.is_empty() {
                    list_column.add_child(self.render_message(
                        "No open issues are assigned to you.".to_string(),
                        None,
                        appearance,
                    ));
                } else if visible.is_empty() {
                    list_column.add_child(self.render_message(
                        "No issues match these filters.".to_string(),
                        None,
                        appearance,
                    ));
                }
                let now = Local::now();
                for (index, issue) in visible.into_iter().enumerate().take(MAX_ISSUES) {
                    list_column.add_child(self.render_row(issue, index, now, appearance));
                }
                let mut footer = Vec::new();
                if snapshot.truncated {
                    footer.push(format!("Showing the first {MAX_ISSUES} issues"));
                }
                if let Some(updated) = model.last_updated() {
                    footer.push(format!("Updated {}", ago(updated.elapsed().as_secs())));
                }
                if !footer.is_empty() {
                    list_column.add_child(
                        Container::new(
                            Text::new_inline(footer.join(" · "), appearance.ui_font_family(), 11.)
                                .with_color(theme.hint_text_color(theme.background()).into())
                                .finish(),
                        )
                        .with_margin_top(8.)
                        .with_margin_left(6.)
                        .finish(),
                    );
                }
                NewScrollable::vertical(
                    SingleAxisConfig::Clipped {
                        handle: self.scroll_state.clone(),
                        child: Container::new(list_column.finish())
                            .with_horizontal_padding(6.)
                            .with_padding_bottom(12.)
                            .finish(),
                    },
                    theme.nonactive_ui_detail().into(),
                    theme.active_ui_detail().into(),
                    Fill::None,
                )
                .finish()
            }
        };
        column.add_child(Shrinkable::new(1., body).finish());
        column.finish()
    }
}

fn dot_element(color: ColorU, size: f32) -> Box<dyn Element> {
    Container::new(
        ConstrainedBox::new(Empty::new().finish())
            .with_width(size)
            .with_height(size)
            .finish(),
    )
    .with_background_color(color)
    .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
    .finish()
}

fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", seconds / 60),
        _ => format!("{} h ago", seconds / 3600),
    }
}

impl Entity for LinearPanelView {
    type Event = LinearPanelEvent;
}

impl View for LinearPanelView {
    fn ui_name() -> &'static str {
        "LinearPanelView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let body = match self.model.as_ref(app).auth() {
            AuthPhase::SignedOut => self.render_connect(app),
            AuthPhase::SigningIn => self.render_signing_in(appearance),
            AuthPhase::SignedIn => self.render_signed_in(app),
        };
        Flex::column()
            .with_child(self.render_header(app))
            .with_child(Shrinkable::new(1., body).finish())
            .finish()
    }

    fn on_window_closed(&mut self, ctx: &mut ViewContext<Self>) {
        self.set_visible(false, ctx);
    }
}

impl TypedActionView for LinearPanelView {
    type Action = LinearPanelAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            LinearPanelAction::SignIn => {
                self.model.update(ctx, |model, ctx| model.sign_in(ctx));
            }
            LinearPanelAction::CancelSignIn => {
                self.model
                    .update(ctx, |model, ctx| model.cancel_sign_in(ctx));
            }
            LinearPanelAction::SignOut => {
                let sort = self.filters.sort;
                self.filters = Filters::default();
                self.filters.sort = sort;
                self.open_menu = None;
                self.search_editor
                    .update(ctx, |editor, ctx| editor.clear_buffer(ctx));
                self.model.update(ctx, |model, ctx| model.sign_out(ctx));
            }
            LinearPanelAction::Refresh => {
                self.model.update(ctx, |model, ctx| model.refresh(ctx));
            }
            LinearPanelAction::ToggleMenu(menu) => {
                self.open_menu = (self.open_menu != Some(*menu)).then_some(*menu);
                ctx.notify();
            }
            LinearPanelAction::SetFilter(kind, value) => {
                self.filters.set(*kind, value.clone());
                self.open_menu = None;
                ctx.notify();
            }
            LinearPanelAction::SetSort(sort) => {
                self.filters.sort = *sort;
                self.open_menu = None;
                let order = sort.fetch_order();
                self.model
                    .update(ctx, |model, ctx| model.set_fetch_order(order, ctx));
                ctx.notify();
            }
            LinearPanelAction::InsertId(identifier) => {
                ctx.emit(LinearPanelEvent::InsertText(list::insert_text(identifier)));
            }
            LinearPanelAction::OpenIssue(url) => {
                if list::is_linear_url(url) {
                    ctx.open_url(url);
                } else {
                    log::warn!("Not opening a Linear issue URL outside linear.app");
                }
            }
        }
    }
}
