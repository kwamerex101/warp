//! The browser content of the right panel: a header with navigation and the address bar, and the
//! live page frame.

use std::time::Duration;

use instant::Instant;
use pathfinder_color::ColorU;
use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::Vector2F;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::icons;
use warp_core::ui::theme::color::internal_colors;
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::clipboard::ImageData;
use warpui::elements::{
    Align, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Element, Empty, Fill, Flex,
    Hoverable, Image, MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement, Radius,
    Shrinkable, Text,
};
use warpui::image_cache::CacheOption;
use warpui::keymap::macros::*;
use warpui::keymap::{FixedBinding, Keystroke};
use warpui::platform::Cursor;
use warpui::text_layout::ClipConfig;
use warpui::ui_components::button::ButtonVariant;
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use warpui::{
    AppContext, BlurContext, Entity, FocusContext, ModelHandle, SingletonEntity, TypedActionView,
    View, ViewContext, ViewHandle,
};

use super::CDP_PORT;
use super::cdp::DialogKind;
use super::keys::{KeyInput, PanelCommand, map_keystroke};
use super::model::{BrowserEvent, BrowserModel, BrowserStatus, MouseInput, should_persist_url};
use super::surface::BrowserSurface;
use crate::editor::{EditorView, Event as EditorEvent, SingleLineEditorOptions, TextOptions};
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::ui_components::buttons::icon_button_with_color;
use crate::util::bindings::CustomAction;
use crate::workspace::WorkspaceAction;
use crate::workspace::view::imirror::{SurfaceHandle, aspect_fit};

const STATUS_DOT_SIZE: f32 = 8.;
/// Surfaces only know their size after painting, so the panel re-measures them on a timer.
const VIEWPORT_POLL_INTERVAL: Duration = Duration::from_millis(200);
const SCROLL_BATCH_INTERVAL: Duration = Duration::from_millis(16);
const MOVE_MIN_INTERVAL: Duration = Duration::from_millis(30);
/// Pixels per line for non-precise (legacy mouse wheel) deltas, matching `Scrollable`.
const PIXELS_PER_WHEEL_LINE: f32 = 40.;
const MENU_ENTRY_COUNT: usize = 4;
const PAGE_CONTEXT_FLAG: &str = "BrowserPage";

/// Keystrokes claimed while the page has focus, so they reach the page before workspace
/// bindings. Each one must map to something other than [`KeyInput::PassToApp`].
const PAGE_KEYSTROKES: [&str; 19] = [
    "cmd-l",
    "cmd-r",
    "cmd-[",
    "cmd-]",
    "escape",
    "tab",
    "shift-tab",
    "enter",
    "numpadenter",
    "backspace",
    "delete",
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
];

/// Edit shortcuts that macOS delivers as menu actions rather than keystrokes.
const PAGE_EDIT_ACTIONS: [(CustomAction, &str); 6] = [
    (CustomAction::Copy, "cmd-c"),
    (CustomAction::Cut, "cmd-x"),
    (CustomAction::Paste, "cmd-v"),
    (CustomAction::SelectAll, "cmd-a"),
    (CustomAction::Undo, "cmd-z"),
    (CustomAction::Redo, "cmd-shift-Z"),
];

#[derive(Clone, Debug)]
pub enum BrowserPanelAction {
    /// Positions are logical pixels relative to the frame surface's top-left corner.
    PointerDown {
        position: Vector2F,
        click_count: u32,
    },
    PointerMoved {
        position: Vector2F,
    },
    PointerUp {
        position: Vector2F,
    },
    Wheel {
        position: Vector2F,
        delta: Vector2F,
        precise: bool,
    },
    Key(Keystroke),
    Text(String),
    Back,
    Forward,
    Reload,
    ToggleMenu,
    ConnectAgents,
    DisconnectAgents,
    Screenshot,
    OpenInChrome,
    StopBrowser,
    Retry,
    AnswerDialog {
        accept: bool,
    },
}

/// Browser operations that can be started from outside the panel, such as the command palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserCommand {
    ConnectAgents,
    DisconnectAgents,
    Stop,
}

pub enum BrowserPanelEvent {
    /// A full-size PNG of the page, or why capturing it failed.
    Screenshot(Result<ImageData, String>),
    Toast(String),
}

#[derive(Default)]
struct MouseStates {
    back: MouseStateHandle,
    forward: MouseStateHandle,
    reload: MouseStateHandle,
    menu: MouseStateHandle,
    close: MouseStateHandle,
    retry: MouseStateHandle,
    dialog_ok: MouseStateHandle,
    dialog_cancel: MouseStateHandle,
    menu_entries: [MouseStateHandle; MENU_ENTRY_COUNT],
}

struct PendingScroll {
    position: Vector2F,
    delta: Vector2F,
}

pub struct BrowserPanelView {
    model: ModelHandle<BrowserModel>,
    surface: SurfaceHandle,
    address_editor: ViewHandle<EditorView>,
    dialog_editor: ViewHandle<EditorView>,
    /// Whether the address field has the user's edits, so frame updates don't overwrite them.
    is_editing_address: bool,
    shown_dialog_message: Option<String>,
    is_visible: bool,
    is_focused: bool,
    is_capturing_screenshot: bool,
    is_menu_open: bool,
    last_move: Option<Instant>,
    pending_scroll: Option<PendingScroll>,
    viewport_poll: Option<SpawnedFutureHandle>,
    mouse_states: MouseStates,
}

fn single_line_editor(
    placeholder: &str,
    select_all_on_focus: bool,
    ctx: &mut ViewContext<BrowserPanelView>,
) -> ViewHandle<EditorView> {
    ctx.add_view(|ctx| {
        let font_size = Appearance::as_ref(ctx).ui_font_size();
        let mut editor = EditorView::single_line(
            SingleLineEditorOptions {
                text: TextOptions {
                    font_size_override: Some(font_size),
                    ..Default::default()
                },
                select_all_on_focus,
                ..Default::default()
            },
            ctx,
        );
        editor.set_placeholder_text(placeholder, ctx);
        editor
    })
}

impl BrowserPanelView {
    pub fn init(app: &mut warpui::AppContext) {
        let in_page = || id!(Self::ui_name()) & id!(PAGE_CONTEXT_FLAG) & !id!("IMEOpen");
        let mut bindings = Vec::new();
        for key in PAGE_KEYSTROKES {
            bindings.push(FixedBinding::new(
                key,
                BrowserPanelAction::Key(Self::keystroke(key)),
                in_page(),
            ));
        }
        for (custom, key) in PAGE_EDIT_ACTIONS {
            bindings.push(FixedBinding::custom(
                custom,
                BrowserPanelAction::Key(Self::keystroke(key)),
                "Browser page edit shortcut",
                in_page(),
            ));
        }
        app.register_fixed_bindings(bindings);
    }

    fn keystroke(source: &str) -> Keystroke {
        Keystroke::parse(source).expect("page keystrokes are valid")
    }

    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let model = super::model_handle(ctx);
        ctx.subscribe_to_model(&model, |me, _, event, ctx| match event {
            BrowserEvent::Changed => me.on_model_changed(ctx),
            BrowserEvent::Screenshot(result) => {
                if std::mem::take(&mut me.is_capturing_screenshot) {
                    ctx.emit(BrowserPanelEvent::Screenshot(result.clone()));
                }
            }
            BrowserEvent::Toast(message) => {
                if ctx.windows().active_window() == Some(ctx.window_id()) {
                    ctx.emit(BrowserPanelEvent::Toast(message.clone()));
                }
            }
        });

        let address_editor = single_line_editor("Search or enter address", true, ctx);
        ctx.subscribe_to_view(&address_editor, |me, _, event, ctx| match event {
            EditorEvent::Enter => me.submit_address(ctx),
            EditorEvent::Escape => {
                me.is_editing_address = false;
                me.sync_address(ctx);
                ctx.focus_self();
            }
            // The panel's own updates arrive here too and must not count as the user typing.
            EditorEvent::Edited(origin) if !origin.is_user() => {}
            EditorEvent::Edited(_) | EditorEvent::Focused => me.is_editing_address = true,
            EditorEvent::Blurred => {
                me.is_editing_address = false;
                me.sync_address(ctx);
            }
            _ => {}
        });
        let dialog_editor = single_line_editor("", false, ctx);
        ctx.subscribe_to_view(&dialog_editor, |me, _, event, ctx| {
            if matches!(event, EditorEvent::Enter) {
                me.answer_dialog(true, ctx);
            }
        });

        let mut view = Self {
            model,
            surface: SurfaceHandle::default(),
            address_editor,
            dialog_editor,
            is_editing_address: false,
            shown_dialog_message: None,
            is_visible: false,
            is_focused: false,
            is_capturing_screenshot: false,
            is_menu_open: false,
            last_move: None,
            pending_scroll: None,
            viewport_poll: None,
            mouse_states: MouseStates::default(),
        };
        view.sync_address(ctx);
        view
    }

    /// Registers or unregisters this panel's surface, which starts and stops the page stream.
    pub fn set_visible(&mut self, is_visible: bool, ctx: &mut ViewContext<Self>) {
        if self.is_visible == is_visible {
            return;
        }
        self.is_visible = is_visible;
        let view_id = ctx.view_id();
        if is_visible {
            let surface = self.surface.clone();
            self.model.update(ctx, |model, ctx| {
                model.register_surface(view_id, surface, ctx)
            });
            self.schedule_viewport_poll(ctx);
        } else {
            self.pending_scroll = None;
            self.is_menu_open = false;
            if let Some(poll) = self.viewport_poll.take() {
                poll.abort();
            }
            self.model
                .update(ctx, |model, ctx| model.unregister_surface(view_id, ctx));
        }
    }

    pub fn run_command(&mut self, command: BrowserCommand, ctx: &mut ViewContext<Self>) {
        self.model.update(ctx, |model, ctx| match command {
            BrowserCommand::ConnectAgents => model.connect_agents(ctx),
            BrowserCommand::DisconnectAgents => model.disconnect_agents(ctx),
            BrowserCommand::Stop => model.stop_browser(ctx),
        });
    }

    /// Captures the page at full size and emits [`BrowserPanelEvent::Screenshot`].
    pub fn capture_screenshot(&mut self, ctx: &mut ViewContext<Self>) {
        self.is_capturing_screenshot = true;
        self.model
            .update(ctx, |model, ctx| model.capture_screenshot(ctx));
    }

    fn schedule_viewport_poll(&mut self, ctx: &mut ViewContext<Self>) {
        self.viewport_poll = Some(
            ctx.spawn(Timer::after(VIEWPORT_POLL_INTERVAL), |me, _, ctx| {
                if me.is_visible {
                    me.model
                        .update(ctx, |model, ctx| model.refresh_viewport(ctx));
                    me.schedule_viewport_poll(ctx);
                }
            }),
        );
    }

    fn is_live(&self, app: &AppContext) -> bool {
        *self.model.as_ref(app).status() == BrowserStatus::Live
    }

    fn on_model_changed(&mut self, ctx: &mut ViewContext<Self>) {
        if !self.is_live(ctx) {
            self.pending_scroll = None;
        }
        self.sync_address(ctx);
        self.sync_dialog(ctx);
        ctx.notify();
    }

    fn sync_address(&mut self, ctx: &mut ViewContext<Self>) {
        if self.is_editing_address {
            return;
        }
        let url = self.model.as_ref(ctx).url().to_owned();
        self.address_editor.update(ctx, |editor, ctx| {
            if editor.buffer_text(ctx) != url {
                editor.system_reset_buffer_text(&url, ctx);
            }
        });
    }

    /// Prefills the prompt field once per dialog.
    fn sync_dialog(&mut self, ctx: &mut ViewContext<Self>) {
        let dialog = self.model.as_ref(ctx).pending_dialog().cloned();
        let message = dialog.as_ref().map(|dialog| dialog.message.clone());
        if message == self.shown_dialog_message {
            return;
        }
        self.shown_dialog_message = message;
        if let Some(dialog) = dialog.filter(|dialog| dialog.kind == DialogKind::Prompt) {
            self.dialog_editor.update(ctx, |editor, ctx| {
                editor.set_buffer_text_ignoring_undo(&dialog.default_prompt, ctx);
            });
        }
    }

    fn submit_address(&mut self, ctx: &mut ViewContext<Self>) {
        let text = self.address_editor.as_ref(ctx).buffer_text(ctx);
        self.is_editing_address = false;
        self.model
            .update(ctx, |model, ctx| model.navigate(&text, ctx));
        self.sync_address(ctx);
        ctx.focus_self();
    }

    fn answer_dialog(&mut self, accept: bool, ctx: &mut ViewContext<Self>) {
        let is_prompt = self
            .model
            .as_ref(ctx)
            .pending_dialog()
            .is_some_and(|dialog| dialog.kind == DialogKind::Prompt);
        let prompt_text = is_prompt.then(|| self.dialog_editor.as_ref(ctx).buffer_text(ctx));
        self.model.update(ctx, |model, ctx| {
            model.answer_dialog(accept, prompt_text, ctx)
        });
        ctx.focus_self();
    }

    /// The rect the frame is drawn in, in surface-local coordinates.
    fn image_rect(&self, app: &AppContext) -> Option<RectF> {
        let frame_size = self.model.as_ref(app).frame_size()?;
        let bounds = self.surface.borrow().local_bounds()?;
        aspect_fit(bounds, frame_size.to_f32())
    }

    fn send_mouse(
        &mut self,
        position: Vector2F,
        ctx: &mut ViewContext<Self>,
        build: impl FnOnce(Vector2F, RectF) -> MouseInput,
    ) {
        if !self.is_live(ctx) {
            return;
        }
        let Some(image_rect) = self.image_rect(ctx) else {
            return;
        };
        let input = build(position, image_rect);
        self.model
            .update(ctx, |model, ctx| model.send_mouse(input, ctx));
    }

    fn handle_pointer_down(
        &mut self,
        position: Vector2F,
        click_count: u32,
        ctx: &mut ViewContext<Self>,
    ) {
        ctx.focus_self();
        self.send_mouse(position, ctx, |point, image_rect| MouseInput::Down {
            point,
            image_rect,
            click_count,
        });
    }

    fn handle_pointer_moved(&mut self, position: Vector2F, ctx: &mut ViewContext<Self>) {
        let now = Instant::now();
        if self
            .last_move
            .is_some_and(|last| now.duration_since(last) < MOVE_MIN_INTERVAL)
        {
            return;
        }
        self.last_move = Some(now);
        self.send_mouse(position, ctx, |point, image_rect| MouseInput::Move {
            point,
            image_rect,
        });
    }

    fn handle_pointer_up(&mut self, position: Vector2F, ctx: &mut ViewContext<Self>) {
        self.send_mouse(position, ctx, |point, image_rect| MouseInput::Up {
            point,
            image_rect,
        });
    }

    /// Wheel events are summed for a few milliseconds so a fast trackpad flick is one command.
    fn handle_wheel(
        &mut self,
        position: Vector2F,
        delta: Vector2F,
        precise: bool,
        ctx: &mut ViewContext<Self>,
    ) {
        if !self.is_live(ctx) {
            return;
        }
        // Warp reports content displacement, while the page expects the scroll direction.
        let scale = if precise { -1. } else { -PIXELS_PER_WHEEL_LINE };
        let delta = delta * scale;
        if let Some(pending) = &mut self.pending_scroll {
            pending.position = position;
            pending.delta += delta;
            return;
        }
        self.pending_scroll = Some(PendingScroll { position, delta });
        ctx.spawn(Timer::after(SCROLL_BATCH_INTERVAL), |me, _, ctx| {
            if let Some(PendingScroll { position, delta }) = me.pending_scroll.take() {
                me.send_mouse(position, ctx, |point, image_rect| MouseInput::Wheel {
                    point,
                    image_rect,
                    dx: delta.x(),
                    dy: delta.y(),
                });
            }
        });
    }

    fn handle_key(&mut self, keystroke: &Keystroke, ctx: &mut ViewContext<Self>) {
        match map_keystroke(keystroke) {
            KeyInput::PanelCommand(PanelCommand::FocusAddressBar) => {
                ctx.focus(&self.address_editor);
                self.address_editor
                    .update(ctx, |editor, ctx| editor.select_all(ctx));
            }
            KeyInput::PassToApp => {}
            input => {
                if self.is_live(ctx) {
                    self.model
                        .update(ctx, |model, ctx| model.send_key(input, ctx));
                }
            }
        }
    }

    fn open_in_chrome(&mut self, ctx: &mut ViewContext<Self>) {
        let url = self.model.as_ref(ctx).url().to_owned();
        if should_persist_url(&url) {
            ctx.open_url(&url);
        }
    }

    fn render_status_dot(status: &BrowserStatus, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let color: ColorU = match status {
            BrowserStatus::Live => theme.ui_green_color(),
            BrowserStatus::Idle | BrowserStatus::Starting => {
                theme.disabled_text_color(theme.background()).into_solid()
            }
            BrowserStatus::PortInUse | BrowserStatus::ChromeMissing | BrowserStatus::Error(_) => {
                theme.ui_error_color()
            }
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
        .with_margin_right(4.)
        .finish()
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
        let status = self.model.as_ref(app).status();
        let address = appearance
            .ui_builder()
            .text_input(self.address_editor.clone())
            .with_style(UiComponentStyles {
                padding: Some(Coords {
                    top: 4.,
                    bottom: 4.,
                    left: 10.,
                    right: 10.,
                }),
                background: Some(theme.surface_2().into()),
                ..Default::default()
            })
            .build()
            .finish();
        // The editor fills any height it is given; a column offers it only its content's.
        let address_field = Flex::column()
            .with_main_axis_size(MainAxisSize::Max)
            .with_main_axis_alignment(MainAxisAlignment::Center)
            .with_child(address)
            .finish();

        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_child(self.header_icon_button(
                icons::Icon::ArrowLeft,
                "Back",
                &self.mouse_states.back,
                |ctx| ctx.dispatch_typed_action(BrowserPanelAction::Back),
                appearance,
            ))
            .with_child(self.header_icon_button(
                icons::Icon::ArrowRight,
                "Forward",
                &self.mouse_states.forward,
                |ctx| ctx.dispatch_typed_action(BrowserPanelAction::Forward),
                appearance,
            ))
            .with_child(self.header_icon_button(
                icons::Icon::Refresh,
                "Reload",
                &self.mouse_states.reload,
                |ctx| ctx.dispatch_typed_action(BrowserPanelAction::Reload),
                appearance,
            ))
            .with_child(
                Shrinkable::new(
                    1.,
                    Container::new(address_field).with_margin_left(4.).finish(),
                )
                .finish(),
            )
            .with_child(Self::render_status_dot(status, appearance))
            .with_child(self.header_icon_button(
                icons::Icon::DotsHorizontal,
                "More",
                &self.mouse_states.menu,
                |ctx| ctx.dispatch_typed_action(BrowserPanelAction::ToggleMenu),
                appearance,
            ))
            .with_child(self.header_icon_button(
                icons::Icon::X,
                "Close panel",
                &self.mouse_states.close,
                |ctx| ctx.dispatch_typed_action(WorkspaceAction::ToggleBrowserPanel),
                appearance,
            ))
            .finish();

        Container::new(
            ConstrainedBox::new(row)
                .with_height(PANE_HEADER_HEIGHT)
                .finish(),
        )
        .with_padding_left(12.)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    fn render_menu(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let model = self.model.as_ref(app);
        let is_connected = model
            .agent_status()
            .is_some_and(|status| status.claude == Some(true) || status.codex == Some(true));
        let agents_entry = if is_connected {
            ("Disconnect agents", BrowserPanelAction::DisconnectAgents)
        } else {
            ("Connect agents", BrowserPanelAction::ConnectAgents)
        };
        let entries = [
            agents_entry,
            ("Screenshot to chat", BrowserPanelAction::Screenshot),
            ("Open in Chrome", BrowserPanelAction::OpenInChrome),
            ("Stop browser", BrowserPanelAction::StopBrowser),
        ];
        let mut menu = Flex::column();
        for ((label, action), mouse_state) in
            entries.into_iter().zip(&self.mouse_states.menu_entries)
        {
            menu.add_child(
                Hoverable::new(mouse_state.clone(), move |state| {
                    let background = if state.is_hovered() {
                        internal_colors::fg_overlay_2(theme).into()
                    } else {
                        Fill::None
                    };
                    Container::new(
                        Text::new_inline(label.to_string(), appearance.ui_font_family(), 12.)
                            .with_color(theme.main_text_color(theme.background()).into())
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
        Container::new(menu.finish())
            .with_uniform_padding(4.)
            .with_margin_left(12.)
            .with_margin_right(12.)
            .with_margin_bottom(6.)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .finish()
    }

    fn render_text_button(
        &self,
        label: &str,
        variant: ButtonVariant,
        mouse_state: &MouseStateHandle,
        action: BrowserPanelAction,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        Container::new(
            appearance
                .ui_builder()
                .button(variant, mouse_state.clone())
                .with_text_label(label.to_string())
                .build()
                .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
                .with_cursor(Cursor::PointingHand)
                .finish(),
        )
        .with_margin_left(6.)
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
                    ButtonVariant::Text,
                    &self.mouse_states.retry,
                    BrowserPanelAction::Retry,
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

    fn render_dialog_bar(&self, app: &AppContext) -> Option<Box<dyn Element>> {
        let dialog = self.model.as_ref(app).pending_dialog()?;
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let mut content = Flex::column().with_child(
            Text::new(
                dialog.message.clone(),
                appearance.ui_font_family(),
                appearance.ui_font_size(),
            )
            .with_color(theme.main_text_color(theme.background()).into())
            .finish(),
        );
        if dialog.kind == DialogKind::Prompt {
            content.add_child(
                Container::new(
                    appearance
                        .ui_builder()
                        .text_input(self.dialog_editor.clone())
                        .build()
                        .finish(),
                )
                .with_margin_top(6.)
                .finish(),
            );
        }
        let mut buttons = Flex::row().with_main_axis_size(MainAxisSize::Max);
        buttons.add_child(self.render_text_button(
            "OK",
            ButtonVariant::Accent,
            &self.mouse_states.dialog_ok,
            BrowserPanelAction::AnswerDialog { accept: true },
            appearance,
        ));
        if dialog.kind != DialogKind::Alert {
            buttons.add_child(self.render_text_button(
                "Cancel",
                ButtonVariant::Secondary,
                &self.mouse_states.dialog_cancel,
                BrowserPanelAction::AnswerDialog { accept: false },
                appearance,
            ));
        }
        content.add_child(
            Container::new(buttons.finish())
                .with_margin_top(8.)
                .finish(),
        );
        Some(
            Container::new(content.finish())
                .with_uniform_padding(10.)
                .with_background(internal_colors::fg_overlay_2(theme))
                .finish(),
        )
    }

    fn render_body(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let model = self.model.as_ref(app);
        let content = match (model.status(), model.current_frame_asset()) {
            (BrowserStatus::ChromeMissing, _) => {
                self.render_message("Google Chrome is not installed", true, appearance)
            }
            (BrowserStatus::PortInUse, _) => self.render_message(
                &format!("Port {CDP_PORT} is in use by another program"),
                true,
                appearance,
            ),
            (BrowserStatus::Error(reason), _) => self.render_message(reason, true, appearance),
            (BrowserStatus::Idle | BrowserStatus::Starting, _) => {
                self.render_message("Starting Chrome…", false, appearance)
            }
            (BrowserStatus::Live, None) => {
                self.render_message("Waiting for the first frame…", false, appearance)
            }
            (BrowserStatus::Live, Some(asset)) => {
                Image::new(asset, CacheOption::Original).contain().finish()
            }
        };
        let surface = BrowserSurface::new(content, self.surface.clone(), self.is_focused).finish();
        match self.render_dialog_bar(app) {
            Some(bar) => Flex::column()
                .with_child(bar)
                .with_child(Shrinkable::new(1., surface).finish())
                .finish(),
            None => surface,
        }
    }
}

impl Entity for BrowserPanelView {
    type Event = BrowserPanelEvent;
}

impl View for BrowserPanelView {
    fn ui_name() -> &'static str {
        "BrowserPanelView"
    }

    fn keymap_context(&self, _: &AppContext) -> warpui::keymap::Context {
        let mut context = Self::default_keymap_context();
        if self.is_focused {
            context.set.insert(PAGE_CONTEXT_FLAG);
        }
        context
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let mut column = Flex::column().with_child(self.render_header(app));
        if self.is_menu_open {
            column.add_child(self.render_menu(app));
        }
        column
            .with_child(Shrinkable::new(1., self.render_body(app)).finish())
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

impl TypedActionView for BrowserPanelView {
    type Action = BrowserPanelAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            BrowserPanelAction::PointerDown {
                position,
                click_count,
            } => self.handle_pointer_down(*position, *click_count, ctx),
            BrowserPanelAction::PointerMoved { position } => {
                self.handle_pointer_moved(*position, ctx);
            }
            BrowserPanelAction::PointerUp { position } => self.handle_pointer_up(*position, ctx),
            BrowserPanelAction::Wheel {
                position,
                delta,
                precise,
            } => self.handle_wheel(*position, *delta, *precise, ctx),
            BrowserPanelAction::Key(keystroke) => self.handle_key(keystroke, ctx),
            BrowserPanelAction::Text(text) => {
                if self.is_live(ctx) {
                    let input = KeyInput::InsertText(text.clone());
                    self.model
                        .update(ctx, |model, ctx| model.send_key(input, ctx));
                }
            }
            BrowserPanelAction::Back => self.model.update(ctx, |model, ctx| model.back(ctx)),
            BrowserPanelAction::Forward => {
                self.model.update(ctx, |model, ctx| model.forward(ctx));
            }
            BrowserPanelAction::Reload => self.model.update(ctx, |model, ctx| model.reload(ctx)),
            BrowserPanelAction::ToggleMenu => {
                self.is_menu_open = !self.is_menu_open;
                ctx.notify();
            }
            BrowserPanelAction::ConnectAgents => {
                self.is_menu_open = false;
                self.run_command(BrowserCommand::ConnectAgents, ctx);
                ctx.notify();
            }
            BrowserPanelAction::DisconnectAgents => {
                self.is_menu_open = false;
                self.run_command(BrowserCommand::DisconnectAgents, ctx);
                ctx.notify();
            }
            BrowserPanelAction::Screenshot => {
                self.is_menu_open = false;
                self.capture_screenshot(ctx);
                ctx.notify();
            }
            BrowserPanelAction::OpenInChrome => {
                self.is_menu_open = false;
                self.open_in_chrome(ctx);
                ctx.notify();
            }
            BrowserPanelAction::StopBrowser => {
                self.is_menu_open = false;
                self.run_command(BrowserCommand::Stop, ctx);
                ctx.notify();
            }
            BrowserPanelAction::Retry => self.model.update(ctx, |model, ctx| model.retry(ctx)),
            BrowserPanelAction::AnswerDialog { accept } => self.answer_dialog(*accept, ctx),
        }
    }
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
