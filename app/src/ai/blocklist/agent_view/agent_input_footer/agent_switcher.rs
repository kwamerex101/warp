//! The clickable agent icon at the left of the CLI agent footer (WarpOss): a menu to switch
//! the pane to another installed CLI agent, and the switch's progress.

use std::sync::Arc;

use parking_lot::FairMutex;
use pathfinder_geometry::vector::vec2f;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::color::ContrastingColor;
use warp_core::ui::color::contrast::MinimumAllowedContrast;
use warp_core::ui::icons::Icon;
use warp_core::ui::theme::Fill;
use warp_core::ui::theme::color::internal_colors;
use warpui::elements::{
    ChildAnchor, ChildView, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Flex,
    Hoverable, MouseStateHandle, OffsetPositioning, ParentElement, PositionedElementAnchor,
    PositionedElementOffsetBounds, Radius, SavePosition, Stack, Text,
};
use warpui::platform::Cursor;
use warpui::{
    AppContext, Element, Entity, EntityId, SingletonEntity, TypedActionView, View, ViewContext,
    ViewHandle,
};

use super::AgentInputButtonTheme;
use crate::menu::{Event as MenuEvent, Menu, MenuItem, MenuItemFields};
use crate::terminal::agent_handoff::switch::SwitchPhase;
use crate::terminal::agent_handoff::{
    AgentHandoffEvent, AgentHandoffModel, AgentSwitchRequest, HandoffAgent,
};
use crate::terminal::cli_agent_sessions::CLIAgentSessionsModel;
use crate::terminal::{CLIAgent, TerminalModel};
use crate::view_components::action_button::{ActionButton, ButtonSize};

const MENU_WIDTH: f32 = 180.;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSwitcherAction {
    ToggleMenu,
    Request(AgentSwitchRequest),
}

pub struct AgentSwitcher {
    terminal_view_id: EntityId,
    terminal_model: Arc<FairMutex<TerminalModel>>,
    icon_mouse_state: MouseStateHandle,
    menu: ViewHandle<Menu<AgentSwitcherAction>>,
    menu_open: bool,
    force_quit_button: ViewHandle<ActionButton>,
    dismiss_button: ViewHandle<ActionButton>,
}

impl Entity for AgentSwitcher {
    type Event = AgentSwitchRequest;
}

impl AgentSwitcher {
    pub fn new(
        terminal_view_id: EntityId,
        terminal_model: Arc<FairMutex<TerminalModel>>,
        ctx: &mut ViewContext<Self>,
    ) -> Self {
        let menu = ctx.add_typed_action_view(|_| {
            Menu::new()
                .with_width(MENU_WIDTH)
                .with_drop_shadow()
                .prevent_interaction_with_other_elements()
        });
        ctx.subscribe_to_view(&menu, |me, _, event, ctx| match event {
            MenuEvent::Close { .. } => me.close_menu(ctx),
            MenuEvent::ItemSelected | MenuEvent::ItemHovered => {}
        });

        let force_quit_button = ctx.add_typed_action_view(|_| {
            ActionButton::new("Force quit", AgentInputButtonTheme)
                .with_size(ButtonSize::XSmall)
                .with_tooltip("Send SIGTERM to the agent")
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(AgentSwitcherAction::Request(
                        AgentSwitchRequest::ForceQuit,
                    ));
                })
        });
        let dismiss_button = ctx.add_typed_action_view(|_| {
            ActionButton::new("", AgentInputButtonTheme)
                .with_icon(Icon::X)
                .with_size(ButtonSize::XSmall)
                .with_tooltip("Stop switching")
                .on_click(|ctx| {
                    ctx.dispatch_typed_action(AgentSwitcherAction::Request(
                        AgentSwitchRequest::Dismiss,
                    ));
                })
        });

        let handoff_model = AgentHandoffModel::handle(ctx);
        ctx.subscribe_to_model(&handoff_model, move |_, _, event, ctx| match event {
            AgentHandoffEvent::Changed {
                terminal_view_id: changed,
            } => {
                if *changed == terminal_view_id {
                    ctx.notify();
                }
            }
        });
        ctx.subscribe_to_model(
            &CLIAgentSessionsModel::handle(ctx),
            move |_, _, event, ctx| {
                if event.terminal_view_id() == terminal_view_id {
                    ctx.notify();
                }
            },
        );
        ctx.observe(&handoff_model, |me, _, ctx| {
            if me.menu_open {
                me.rebuild_menu(ctx);
            }
        });

        Self {
            terminal_view_id,
            terminal_model,
            icon_mouse_state: MouseStateHandle::default(),
            menu,
            menu_open: false,
            force_quit_button,
            dismiss_button,
        }
    }

    fn current_agent(&self, app: &AppContext) -> Option<CLIAgent> {
        CLIAgentSessionsModel::as_ref(app)
            .session(self.terminal_view_id)
            .map(|session| session.agent)
    }

    fn save_position_id(&self) -> String {
        format!("agent_switcher_icon_{}", self.terminal_view_id)
    }

    fn open_menu(&mut self, ctx: &mut ViewContext<Self>) {
        AgentHandoffModel::handle(ctx).update(ctx, |model, ctx| model.refresh_installed(ctx));
        self.menu_open = true;
        self.rebuild_menu(ctx);
        ctx.focus(&self.menu);
        ctx.notify();
    }

    fn close_menu(&mut self, ctx: &mut ViewContext<Self>) {
        if self.menu_open {
            self.menu_open = false;
            ctx.notify();
        }
    }

    fn rebuild_menu(&mut self, ctx: &mut ViewContext<Self>) {
        let current = self
            .current_agent(ctx)
            .and_then(HandoffAgent::from_cli_agent);
        let handoff_model = AgentHandoffModel::as_ref(ctx);
        let items: Vec<MenuItem<AgentSwitcherAction>> = HandoffAgent::ALL
            .into_iter()
            .filter(|&agent| {
                agent.is_always_listed()
                    || current == Some(agent)
                    || handoff_model.is_installed(agent) == Some(true)
            })
            .map(|agent| {
                let installed = handoff_model.is_installed(agent) != Some(false);
                let mut fields = MenuItemFields::new(agent.display_name())
                    .with_on_select_action(AgentSwitcherAction::Request(
                        AgentSwitchRequest::SwitchTo(agent),
                    ))
                    .with_disabled(!installed);
                if let Some(icon) = agent.cli_agent().icon() {
                    fields = fields.with_icon(icon);
                    if let Some(color) = agent.cli_agent().brand_color() {
                        fields = fields.with_override_icon_color(Fill::Solid(color));
                    }
                }
                if current == Some(agent) {
                    fields = fields.with_right_side_icon(Icon::Check);
                }
                if !installed {
                    fields = fields.with_tooltip("Not installed");
                }
                MenuItem::Item(fields)
            })
            .collect();
        self.menu
            .update(ctx, |menu, ctx| menu.set_items(items, ctx));
    }

    fn render_icon(&self, agent: CLIAgent, app: &AppContext) -> Option<Box<dyn Element>> {
        let icon = agent.icon()?;
        let appearance = Appearance::as_ref(app);
        let icon_size = ButtonSize::AgentInputButton.icon_size(appearance, app);
        let background = {
            let model = self.terminal_model.lock();
            if model.is_alt_screen_active() {
                model
                    .alt_screen()
                    .inferred_bg_color()
                    .unwrap_or_else(|| appearance.theme().surface_1().into_solid())
            } else {
                appearance.theme().surface_1().into_solid()
            }
        };
        let icon_color = agent
            .brand_color()
            .map(|color| color.on_background(background, MinimumAllowedContrast::NonText))
            .unwrap_or_else(|| appearance.theme().foreground().into_solid());
        let icon_element =
            ConstrainedBox::new(icon.to_warpui_icon(Fill::Solid(icon_color)).finish())
                .with_width(icon_size)
                .with_height(icon_size)
                .finish();

        if HandoffAgent::from_cli_agent(agent).is_none() {
            return Some(icon_element);
        }

        let theme = appearance.theme().clone();
        let menu_open = self.menu_open;
        let hoverable = Hoverable::new(self.icon_mouse_state.clone(), move |state| {
            let container = Container::new(icon_element)
                .with_uniform_padding(2.)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)));
            if state.is_hovered() || menu_open {
                container
                    .with_background(internal_colors::fg_overlay_3(&theme))
                    .finish()
            } else {
                container.finish()
            }
        })
        .with_cursor(Cursor::PointingHand)
        .on_click(|ctx, _, _| ctx.dispatch_typed_action(AgentSwitcherAction::ToggleMenu))
        .finish();
        Some(SavePosition::new(hoverable, &self.save_position_id()).finish())
    }

    fn render_status(&self, app: &AppContext) -> Option<Box<dyn Element>> {
        let phase = AgentHandoffModel::as_ref(app).phase(self.terminal_view_id);
        let (text, show_buttons) = match phase {
            SwitchPhase::Idle => return None,
            SwitchPhase::Preparing { to, .. } | SwitchPhase::Exiting { to, .. } => {
                (format!("Handing off to {}…", to.display_name()), false)
            }
            SwitchPhase::Stuck {
                from,
                force_quit_sent: false,
                ..
            } => (format!("{} didn't exit", from.display_name()), true),
            SwitchPhase::Stuck {
                from,
                force_quit_sent: true,
                ..
            } => (format!("Force quitting {}…", from.display_name()), false),
            SwitchPhase::Launching { to, .. } | SwitchPhase::Settling { to, .. } => {
                (format!("Starting {}…", to.display_name()), false)
            }
        };
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let label = Text::new(
            text,
            appearance.ui_font_family(),
            appearance.monospace_font_size() - 1.,
        )
        .with_color(internal_colors::text_sub(theme, theme.surface_1()))
        .finish();
        let mut row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(4.)
            .with_child(label);
        if show_buttons {
            row = row
                .with_child(ChildView::new(&self.force_quit_button).finish())
                .with_child(ChildView::new(&self.dismiss_button).finish());
        }
        Some(Container::new(row.finish()).with_padding_left(4.).finish())
    }
}

impl View for AgentSwitcher {
    fn ui_name() -> &'static str {
        "AgentSwitcher"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let mut row = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        if let Some(icon) = self
            .current_agent(app)
            .and_then(|agent| self.render_icon(agent, app))
        {
            row.add_child(icon);
        }
        if let Some(status) = self.render_status(app) {
            row.add_child(status);
        }
        let row = Container::new(row.finish()).with_padding_right(8.).finish();
        if !self.menu_open {
            return row;
        }
        let mut stack = Stack::new().with_child(row);
        stack.add_positioned_overlay_child(
            ChildView::new(&self.menu).finish(),
            OffsetPositioning::offset_from_save_position_element(
                self.save_position_id(),
                vec2f(0., -4.),
                PositionedElementOffsetBounds::WindowByPosition,
                PositionedElementAnchor::TopLeft,
                ChildAnchor::BottomLeft,
            ),
        );
        stack.finish()
    }
}

impl TypedActionView for AgentSwitcher {
    type Action = AgentSwitcherAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AgentSwitcherAction::ToggleMenu => {
                if self.menu_open {
                    self.close_menu(ctx);
                } else {
                    self.open_menu(ctx);
                }
            }
            AgentSwitcherAction::Request(request) => {
                self.close_menu(ctx);
                ctx.emit(*request);
            }
        }
    }
}
