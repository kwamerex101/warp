//! The iMirror content of the right panel: a header with status and controls, and the live frame.

use instant::Instant;

use pathfinder_color::ColorU;
use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::Vector2F;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::icons;
use warp_core::ui::theme::color::internal_colors;
use warpui::r#async::Timer;
use warpui::clipboard::ImageData;
use warpui::elements::{
    Align, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Element, Empty, Flex,
    Image, MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement, Radius, Shrinkable,
    Text,
};
use warpui::fonts::{Properties, Weight};
use warpui::image_cache::CacheOption;
use warpui::platform::Cursor;
use warpui::ui_components::button::{Button, ButtonVariant};
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use warpui::{
    AppContext, BlurContext, Entity, FocusContext, ModelHandle, SingletonEntity, TypedActionView,
    View, ViewContext,
};

use super::input::{
    GestureTracker, SCROLL_BATCH_INTERVAL, ScrollBatch, aspect_fit, normalize, normalize_clamped,
};
use super::model::{IMirrorModel, IMirrorModelEvent, PanelStatus};
use super::surface::{MirrorSurface, SurfaceHandle};
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::ui_components::buttons::icon_button_with_color;
use crate::workspace::WorkspaceAction;

const STATUS_DOT_SIZE: f32 = 8.;
const SCREENSHOT_FILENAME: &str = "iphone-screenshot.png";

#[derive(Clone, Debug)]
pub enum IMirrorPanelAction {
    /// Positions are logical pixels relative to the frame surface's top-left corner.
    PointerDown {
        position: Vector2F,
    },
    PointerDragged {
        position: Vector2F,
    },
    PointerUp {
        position: Vector2F,
    },
    Scroll {
        position: Vector2F,
        delta: Vector2F,
        precise: bool,
    },
    Text(String),
    Home,
    Screenshot,
    OpenInIMirror,
    Retry,
}

pub enum IMirrorPanelEvent {
    /// A full-size PNG of the phone screen, or why capturing it failed.
    Screenshot(Result<ImageData, String>),
}

#[derive(Default)]
struct MouseStates {
    home: MouseStateHandle,
    screenshot: MouseStateHandle,
    open_in_imirror: MouseStateHandle,
    close: MouseStateHandle,
    retry: MouseStateHandle,
}

pub struct IMirrorPanelView {
    model: ModelHandle<IMirrorModel>,
    surface: SurfaceHandle,
    gesture: GestureTracker,
    scroll: ScrollBatch,
    is_visible: bool,
    is_focused: bool,
    is_capturing_screenshot: bool,
    mouse_states: MouseStates,
}

impl IMirrorPanelView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let model = if ctx.has_singleton_model::<IMirrorModel>() {
            IMirrorModel::handle(ctx)
        } else {
            ctx.add_singleton_model(IMirrorModel::new)
        };
        ctx.subscribe_to_model(&model, |me, _, event, ctx| match event {
            IMirrorModelEvent::Changed => {
                if me.panel_status(ctx) != PanelStatus::Live {
                    me.gesture.cancel();
                    me.scroll.clear();
                }
                ctx.notify();
            }
        });
        Self {
            model,
            surface: SurfaceHandle::default(),
            gesture: GestureTracker::default(),
            scroll: ScrollBatch::default(),
            is_visible: false,
            is_focused: false,
            is_capturing_screenshot: false,
            mouse_states: MouseStates::default(),
        }
    }

    /// Starts or stops this panel's share of the frame loop.
    pub fn set_visible(&mut self, is_visible: bool, ctx: &mut ViewContext<Self>) {
        if self.is_visible == is_visible {
            return;
        }
        self.is_visible = is_visible;
        if !is_visible {
            self.gesture.cancel();
            self.scroll.clear();
        }
        let view_id = ctx.view_id();
        let surface = is_visible.then(|| self.surface.clone());
        self.model.update(ctx, |model, ctx| {
            model.set_surface_visible(view_id, surface, ctx);
        });
    }

    /// Captures the phone screen at full size and emits [`IMirrorPanelEvent::Screenshot`].
    pub fn capture_screenshot(&mut self, ctx: &mut ViewContext<Self>) {
        if self.is_capturing_screenshot {
            return;
        }
        let Some(connection) = self.model.as_ref(ctx).connection() else {
            ctx.emit(IMirrorPanelEvent::Screenshot(Err(
                "iMirror isn't connected".to_string(),
            )));
            return;
        };
        self.is_capturing_screenshot = true;
        ctx.spawn(
            async move { connection.screenshot_png().await },
            |me, result, ctx| {
                me.is_capturing_screenshot = false;
                let result = result
                    .map(|png| ImageData {
                        data: png,
                        mime_type: "image/png".to_string(),
                        filename: Some(SCREENSHOT_FILENAME.to_string()),
                    })
                    .map_err(|err| format!("Couldn't capture the phone screen: {err}"));
                ctx.emit(IMirrorPanelEvent::Screenshot(result));
            },
        );
    }

    fn panel_status(&self, app: &AppContext) -> PanelStatus {
        self.model.as_ref(app).panel_status()
    }

    /// The rect the frame is drawn in, in surface-local coordinates.
    fn image_rect(&self, app: &AppContext) -> Option<RectF> {
        let frame_size = self.model.as_ref(app).frame_size()?;
        let bounds = self.surface.borrow().local_bounds()?;
        aspect_fit(bounds, frame_size.to_f32())
    }

    fn handle_pointer_down(&mut self, position: Vector2F, ctx: &mut ViewContext<Self>) {
        ctx.focus_self();
        if self.panel_status(ctx) != PanelStatus::Live {
            return;
        }
        let Some(image) = self.image_rect(ctx) else {
            return;
        };
        match normalize(position, image) {
            Some(normalized) => self.gesture.press(position, normalized, Instant::now()),
            None => self.gesture.cancel(),
        }
    }

    fn handle_pointer_moved(
        &mut self,
        position: Vector2F,
        released: bool,
        ctx: &mut ViewContext<Self>,
    ) {
        if !self.gesture.is_active() {
            return;
        }
        let Some(normalized) = self
            .image_rect(ctx)
            .and_then(|image| normalize_clamped(position, image))
        else {
            self.gesture.cancel();
            return;
        };
        if !released {
            self.gesture.drag(position, normalized, Instant::now());
            return;
        }
        if let Some(event) = self.gesture.release(position, normalized, Instant::now()) {
            self.model
                .update(ctx, |model, ctx| model.send_input(event, ctx));
        }
    }

    fn handle_scroll(
        &mut self,
        position: Vector2F,
        delta: Vector2F,
        precise: bool,
        ctx: &mut ViewContext<Self>,
    ) {
        if self.panel_status(ctx) != PanelStatus::Live {
            return;
        }
        let Some(image) = self.image_rect(ctx) else {
            return;
        };
        let Some(anchor) = normalize(position, image) else {
            return;
        };
        if self.scroll.add(anchor, delta, precise, image) {
            ctx.spawn(Timer::after(SCROLL_BATCH_INTERVAL), |me, _, ctx| {
                if let Some(event) = me.scroll.flush() {
                    me.model
                        .update(ctx, |model, ctx| model.send_input(event, ctx));
                }
            });
        }
    }

    fn render_status_dot(status: PanelStatus, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let color: ColorU = match status {
            PanelStatus::Live => theme.ui_green_color(),
            PanelStatus::ViewOnly | PanelStatus::NoPhone => theme.ui_warning_color(),
            PanelStatus::NotInstalled => theme.ui_error_color(),
            PanelStatus::Starting => theme.disabled_text_color(theme.background()).into_solid(),
        };
        Container::new(
            ConstrainedBox::new(Empty::new().finish())
                .with_width(STATUS_DOT_SIZE)
                .with_height(STATUS_DOT_SIZE)
                .finish(),
        )
        .with_background_color(color)
        .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
        .with_margin_left(8.)
        .finish()
    }

    /// A labelled pill button for the panel header. `primary` uses the theme accent so the main
    /// action stands out from the secondary ones.
    #[allow(clippy::too_many_arguments)]
    fn render_icon_button(
        &self,
        icon: icons::Icon,
        label: &'static str,
        tooltip: &'static str,
        primary: bool,
        mouse_state: &MouseStateHandle,
        action: IMirrorPanelAction,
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

        let content = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                ConstrainedBox::new(icon.to_warpui_icon(content_color).finish())
                    .with_width(14.)
                    .with_height(14.)
                    .finish(),
            )
            .with_child(
                Container::new(
                    Text::new_inline(label.to_string(), appearance.ui_font_family(), 12.)
                        .with_style(Properties::default().weight(Weight::Semibold))
                        .with_color(content_color.into())
                        .finish(),
                )
                .with_margin_left(6.)
                .finish(),
            )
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
        let tooltip_element = appearance
            .ui_builder()
            .tool_tip(tooltip.to_string())
            .build()
            .finish();
        Container::new(
            Button::new(
                mouse_state.clone(),
                default_styles,
                Some(UiComponentStyles {
                    background: Some(hover_background.into()),
                    ..default_styles
                }),
                Some(UiComponentStyles {
                    background: Some(hover_background.into()),
                    ..default_styles
                }),
                None,
            )
            .with_custom_label(content)
            .with_tooltip(move || tooltip_element)
            .build()
            .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
            .with_cursor(Cursor::PointingHand)
            .finish(),
        )
        .with_margin_right(6.)
        .finish()
    }

    fn render_text_button(
        &self,
        label: &str,
        mouse_state: &MouseStateHandle,
        action: IMirrorPanelAction,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        Container::new(
            appearance
                .ui_builder()
                .button(ButtonVariant::Text, mouse_state.clone())
                .with_text_label(label.to_string())
                .build()
                .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
                .with_cursor(Cursor::PointingHand)
                .finish(),
        )
        .with_margin_right(4.)
        .finish()
    }

    fn render_header(&self, status: PanelStatus, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let title = Text::new_inline("iMirror".to_string(), appearance.ui_font_family(), 12.)
            .with_style(Properties::default().weight(Weight::Bold))
            .with_color(theme.sub_text_color(theme.background()).into())
            .finish();

        let left = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_main_axis_size(MainAxisSize::Max)
            .with_child(title)
            .with_child(Self::render_status_dot(status, appearance))
            .finish();

        let mut right = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        if matches!(status, PanelStatus::Live | PanelStatus::ViewOnly) {
            right.add_child(self.render_icon_button(
                icons::Icon::Camera,
                "Screenshot",
                "Add a screenshot of the phone to the chat",
                true,
                &self.mouse_states.screenshot,
                IMirrorPanelAction::Screenshot,
                appearance,
            ));
        }
        if status == PanelStatus::Live {
            right.add_child(self.render_icon_button(
                icons::Icon::Home,
                "Home",
                "Press the phone's Home button",
                false,
                &self.mouse_states.home,
                IMirrorPanelAction::Home,
                appearance,
            ));
        }
        right.add_child(self.render_icon_button(
            icons::Icon::LinkExternal,
            "iMirror",
            "Open in the iMirror app",
            false,
            &self.mouse_states.open_in_imirror,
            IMirrorPanelAction::OpenInIMirror,
            appearance,
        ));
        let close_tooltip = appearance
            .ui_builder()
            .tool_tip("Close panel".to_string())
            .build()
            .finish();
        right.add_child(
            icon_button_with_color(
                appearance,
                icons::Icon::X,
                false,
                self.mouse_states.close.clone(),
                theme.sub_text_color(theme.background()),
            )
            .with_tooltip(move || close_tooltip)
            .build()
            .on_click(|ctx, _, _| ctx.dispatch_typed_action(WorkspaceAction::ToggleIMirrorPanel))
            .with_cursor(Cursor::PointingHand)
            .finish(),
        );

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(Shrinkable::new(1., left).finish())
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

    fn render_message(
        &self,
        message: &str,
        retry: bool,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let mut column = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Text::new(
                    message.to_string(),
                    appearance.ui_font_family(),
                    appearance.ui_font_size(),
                )
                .with_color(theme.sub_text_color(theme.background()).into())
                .finish(),
            );
        if retry {
            column.add_child(
                Container::new(self.render_text_button(
                    "Retry",
                    &self.mouse_states.retry,
                    IMirrorPanelAction::Retry,
                    appearance,
                ))
                .with_margin_top(8.)
                .finish(),
            );
        }
        Container::new(Align::new(column.finish()).finish())
            .with_uniform_padding(16.)
            .finish()
    }

    fn render_body(&self, status: PanelStatus, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let has_frame = self.model.as_ref(app).frame_size().is_some();
        let content = match status {
            PanelStatus::NotInstalled => self.render_message(
                "iMirror is not installed. Install it in /Applications to mirror your iPhone here.",
                true,
                appearance,
            ),
            PanelStatus::Starting => self.render_message("Starting iMirror…", false, appearance),
            PanelStatus::NoPhone => self.render_message("No phone connected.", false, appearance),
            PanelStatus::ViewOnly | PanelStatus::Live if !has_frame => {
                self.render_message("Waiting for the first frame…", false, appearance)
            }
            PanelStatus::ViewOnly | PanelStatus::Live => {
                Image::new(IMirrorModel::frame_source(), CacheOption::Original)
                    .contain()
                    .finish()
            }
        };
        let body = MirrorSurface::new(content, self.surface.clone(), self.is_focused).finish();
        if status != PanelStatus::ViewOnly {
            return body;
        }
        Flex::column()
            .with_child(Shrinkable::new(1., body).finish())
            .with_child(self.render_message(
                "View only: iMirror's input path isn't ready yet.",
                false,
                appearance,
            ))
            .finish()
    }
}

impl Entity for IMirrorPanelView {
    type Event = IMirrorPanelEvent;
}

impl View for IMirrorPanelView {
    fn ui_name() -> &'static str {
        "IMirrorPanelView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let status = self.panel_status(app);
        Flex::column()
            .with_child(self.render_header(status, appearance))
            .with_child(Shrinkable::new(1., self.render_body(status, app)).finish())
            .finish()
    }

    fn on_focus(&mut self, focus_ctx: &FocusContext, ctx: &mut ViewContext<Self>) {
        if focus_ctx.is_self_focused() {
            self.is_focused = true;
            ctx.notify();
        }
    }

    fn on_blur(&mut self, blur_ctx: &BlurContext, ctx: &mut ViewContext<Self>) {
        if blur_ctx.is_self_blurred() {
            self.is_focused = false;
            ctx.notify();
        }
    }

    fn on_window_closed(&mut self, ctx: &mut ViewContext<Self>) {
        self.set_visible(false, ctx);
    }
}

impl TypedActionView for IMirrorPanelView {
    type Action = IMirrorPanelAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            IMirrorPanelAction::PointerDown { position } => {
                self.handle_pointer_down(*position, ctx);
            }
            IMirrorPanelAction::PointerDragged { position } => {
                self.handle_pointer_moved(*position, false, ctx);
            }
            IMirrorPanelAction::PointerUp { position } => {
                self.handle_pointer_moved(*position, true, ctx);
            }
            IMirrorPanelAction::Scroll {
                position,
                delta,
                precise,
            } => self.handle_scroll(*position, *delta, *precise, ctx),
            IMirrorPanelAction::Text(text) => {
                if self.panel_status(ctx) == PanelStatus::Live {
                    let event = super::client::InputEvent::Text { text: text.clone() };
                    self.model
                        .update(ctx, |model, ctx| model.send_input(event, ctx));
                }
            }
            IMirrorPanelAction::Home => {
                self.model.update(ctx, |model, ctx| {
                    model.send_input(super::client::InputEvent::Home, ctx);
                });
            }
            IMirrorPanelAction::Screenshot => self.capture_screenshot(ctx),
            IMirrorPanelAction::OpenInIMirror => {
                self.model
                    .update(ctx, |model, ctx| model.open_in_imirror(ctx));
            }
            IMirrorPanelAction::Retry => {
                self.model.update(ctx, |model, ctx| model.retry(ctx));
            }
        }
    }
}
