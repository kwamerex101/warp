//! The "Third party CLI agents" settings page, shown under the Agents umbrella.
//!
//! Everything on this page controls third-party coding agents (Claude Code,
//! Codex, Gemini CLI) rather than Warp's own AI, so its settings are always
//! interactive regardless of the global AI toggle.

use std::cell::RefCell;
use std::collections::HashMap;

use enum_iterator::all;
use markdown_parser::{FormattedText, FormattedTextFragment, FormattedTextLine};
use regex::Regex;
use settings::{Setting, ToggleableSetting};
use warp_core::send_telemetry_from_ctx;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::theme::color::internal_colors;
use warp_errors::report_if_error;
use warp_features::FeatureFlag;
use warpui::elements::{
    Border, ChildView, Container, CornerRadius, CrossAxisAlignment, Element, Empty, Flex,
    FormattedTextElement, HighlightedHyperlink, MainAxisAlignment, MainAxisSize, MouseStateHandle,
    ParentElement, Radius, Shrinkable, Text,
};
use warpui::keymap::ContextPredicate;
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use warpui::ui_components::switch::SwitchStateHandle;
use warpui::{
    Action, AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext, ViewHandle, id,
};

use super::ai_shared::{
    render_ai_feature_switch, render_ai_setting_toggle, render_toolbar_layout_editor, styles,
    update_editor_interaction_state,
};
#[cfg(target_os = "macos")]
use super::cli_agent_versions::{
    CliAgentVersionsAction, CliAgentVersionsModel, InstalledAgentsMouseStates,
    render_installed_agents,
};
use super::settings_page::{
    AdditionalInfo, CONTENT_FONT_SIZE, LocalOnlyIconState, MatchData, PageTitle, PageType,
    SettingsPageMeta, SettingsPageViewHandle, SettingsWidget, ToggleState, build_toggle_element,
    render_body_item_label,
};
use super::visual_options::{
    CardOption, CardPicker, agent_backend_illustration, agent_logo, render_card_picker_row,
    selected_index,
};
use super::{SettingsAction, SettingsSection, ToggleSettingActionPair, flags};
use crate::TelemetryEvent;
use crate::ai::blocklist::agent_view::agent_input_footer::editor::{
    AgentToolbarEditorMode, AgentToolbarInlineEditor,
};
use crate::ai::local_agent_models::{LocalAgentModels, ModelCatalog};
use crate::ai::local_helper::{LocalAIHelper, LocalHelperCli};
use crate::menu::{MenuItem, MenuItemFields};
use crate::settings::ai::LocalAgentBackend;
use crate::settings::{
    AISettings, AISettingsChangedEvent, AutoDismissRichInputAfterSubmit,
    AutoOpenRichInputOnCLIAgentStart, AutoToggleRichInput, ShouldRenderCLIAgentToolbar,
    SubmitRichInputOnCtrlEnter,
};
use crate::terminal::CLIAgent;
use crate::util::bindings;
use crate::view_components::dropdown::DropdownAction;
use crate::view_components::{Dropdown, SubmittableTextInput, SubmittableTextInputEvent};

const PAGE_TITLE: &str = "Third party CLI agents";
const QUICK_AI_HELPER_CARD_PADDING: f32 = 12.;
const QUICK_AI_HELPER_CARD_CORNER_RADIUS: f32 = 8.;
const QUICK_AI_HELPER_LOGO_DIAMETER: f32 = 28.;
const QUICK_AI_HELPER_BODY_FONT_SIZE: f32 = 12.;
const QUICK_AI_HELPER_LINE_SPACING: f32 = 6.;
const LOCAL_MODEL_NAME_FONT_SIZE: f32 = 14.;
const LOCAL_MODEL_DROPDOWN_WIDTH: f32 = 180.;
const LOCAL_EFFORT_DROPDOWN_WIDTH: f32 = 110.;
const UNAVAILABLE_CHOICE_LABEL: &str = "Unavailable (using default)";

pub struct CLIAgentsPageView {
    page: PageType<Self>,
    local_only_icon_tooltip_states: RefCell<HashMap<String, MouseStateHandle>>,
    cli_agent_footer_command_editor: ViewHandle<SubmittableTextInput>,
    cli_agent_footer_command_mouse_state_handles: Vec<MouseStateHandle>,
    cli_agent_footer_command_agent_dropdowns: Vec<ViewHandle<Dropdown<CLIAgentsPageAction>>>,
    cli_agent_toolbar_inline_editor: ViewHandle<AgentToolbarInlineEditor>,
    /// The Model and Effort selectors per local agent. Empty outside `LocalOnlyNoAccount` builds.
    local_model_dropdowns: Vec<LocalModelDropdowns>,
}

/// One local agent's Model and Effort selectors.
struct LocalModelDropdowns {
    backend: LocalAgentBackend,
    model: ViewHandle<Dropdown<CLIAgentsPageAction>>,
    effort: ViewHandle<Dropdown<CLIAgentsPageAction>>,
}

impl CLIAgentsPageView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let cli_agent_footer_command_editor = ctx.add_typed_action_view(|ctx| {
            let mut input =
                SubmittableTextInput::new(ctx).validate_on_edit(|s| Regex::new(s).is_ok());
            input.set_placeholder_text("command (supports regex)", ctx);
            input
        });
        update_editor_interaction_state(
            cli_agent_footer_command_editor.as_ref(ctx).editor().clone(),
            true,
            ctx,
        );
        ctx.subscribe_to_view(
            &cli_agent_footer_command_editor,
            |_, _, event, ctx| match event {
                SubmittableTextInputEvent::Submit(command) => {
                    AISettings::handle(ctx).update(ctx, |settings, ctx| {
                        settings.add_cli_agent_footer_enabled_command(command, ctx);
                    });
                }
                SubmittableTextInputEvent::Escape => ctx.emit(CLIAgentsPageEvent::FocusModal),
            },
        );

        let cli_agent_footer_command_mouse_state_handles = AISettings::as_ref(ctx)
            .cli_agent_footer_enabled_commands
            .value()
            .keys()
            .map(|_| Default::default())
            .collect();

        let cli_agent_toolbar_inline_editor = ctx.add_typed_action_view(|ctx| {
            AgentToolbarInlineEditor::new(AgentToolbarEditorMode::CLIAgent, ctx)
        });

        #[cfg(target_os = "macos")]
        if FeatureFlag::LocalOnlyNoAccount.is_enabled() {
            CliAgentVersionsModel::ensure_registered(ctx);
            ctx.observe(&CliAgentVersionsModel::handle(ctx), |_, _, ctx| {
                ctx.notify()
            });
        }
        if ctx.has_singleton_model::<LocalAIHelper>() {
            ctx.observe(&LocalAIHelper::handle(ctx), |_, _, ctx| ctx.notify());
        }
        let local_model_dropdowns = if FeatureFlag::LocalOnlyNoAccount.is_enabled() {
            LocalAgentModels::ensure_registered(ctx);
            ctx.observe(&LocalAgentModels::handle(ctx), |me, _, ctx| {
                me.refresh_local_model_dropdowns(ctx);
                ctx.notify();
            });
            LocalAgentBackend::ALL
                .into_iter()
                .map(|backend| LocalModelDropdowns {
                    backend,
                    model: Self::create_local_model_dropdown(LOCAL_MODEL_DROPDOWN_WIDTH, ctx),
                    effort: Self::create_local_model_dropdown(LOCAL_EFFORT_DROPDOWN_WIDTH, ctx),
                })
                .collect()
        } else {
            Vec::new()
        };

        ctx.subscribe_to_model(&AISettings::handle(ctx), |me, _, event, ctx| {
            // Adding or removing a command changes the length of the command
            // list, so both the per-row mouse states and the per-row agent
            // dropdowns have to be rebuilt to stay index-aligned with it.
            if let AISettingsChangedEvent::CLIAgentToolbarEnabledCommands { .. } = event {
                me.cli_agent_footer_command_mouse_state_handles = AISettings::as_ref(ctx)
                    .cli_agent_footer_enabled_commands
                    .value()
                    .keys()
                    .map(|_| Default::default())
                    .collect();
                me.cli_agent_footer_command_agent_dropdowns = Self::create_cli_agent_dropdowns(ctx);
            }
            me.refresh_local_model_dropdowns(ctx);
            ctx.notify();
        });

        let view = Self {
            page: Self::build_page(),
            local_only_icon_tooltip_states: Default::default(),
            cli_agent_footer_command_editor,
            cli_agent_footer_command_mouse_state_handles,
            cli_agent_footer_command_agent_dropdowns: Self::create_cli_agent_dropdowns(ctx),
            cli_agent_toolbar_inline_editor,
            local_model_dropdowns,
        };
        view.refresh_local_model_dropdowns(ctx);
        view
    }

    fn create_local_model_dropdown(
        width: f32,
        ctx: &mut ViewContext<Self>,
    ) -> ViewHandle<Dropdown<CLIAgentsPageAction>> {
        ctx.add_typed_action_view(move |ctx| {
            let mut dropdown = Dropdown::new(ctx);
            dropdown.set_top_bar_max_width(width);
            dropdown.set_menu_width(width + 60., ctx);
            dropdown.set_main_axis_size(MainAxisSize::Min, ctx);
            dropdown
        })
    }

    /// Fills each agent's selectors from its catalog and selects the saved values.
    fn refresh_local_model_dropdowns(&self, ctx: &mut ViewContext<Self>) {
        if self.local_model_dropdowns.is_empty() {
            return;
        }
        for dropdowns in &self.local_model_dropdowns {
            let backend = dropdowns.backend;
            let catalog = LocalAgentModels::as_ref(ctx).catalog(backend).clone();
            let (model, effort) = AISettings::as_ref(ctx).local_agent_model_and_effort(backend);
            let (model, effort) = (model.to_owned(), effort.to_owned());

            let model_choices = local_model_choices(&catalog, &model);
            let selected_model = selected_choice(&model_choices, &model);
            dropdowns.model.update(ctx, |dropdown, ctx| {
                dropdown.set_rich_items(
                    choice_items(&model_choices, |value| {
                        CLIAgentsPageAction::SetLocalAgentModel {
                            backend,
                            model: value,
                        }
                    }),
                    ctx,
                );
                dropdown.set_selected_by_index(selected_model, ctx);
            });

            let effort_choices = local_effort_choices(&catalog, &model, &effort);
            let selected_effort = selected_choice(&effort_choices, &effort);
            dropdowns.effort.update(ctx, |dropdown, ctx| {
                dropdown.set_rich_items(
                    choice_items(&effort_choices, |value| {
                        CLIAgentsPageAction::SetLocalAgentEffort {
                            backend,
                            effort: value,
                        }
                    }),
                    ctx,
                );
                dropdown.set_selected_by_index(selected_effort, ctx);
            });
        }
    }

    fn build_page() -> PageType<Self> {
        let mut widgets: Vec<Box<dyn SettingsWidget<View = Self>>> = vec![];
        // The backend is fixed for the process, so gate it at build time.
        if FeatureFlag::LocalOnlyNoAccount.is_enabled() {
            #[cfg(target_os = "macos")]
            widgets.push(Box::new(InstalledAgentsWidget::default()));
            widgets.push(Box::new(LocalAgentBackendWidget::default()));
            widgets.push(Box::new(LocalAgentModelsWidget));
            widgets.push(Box::new(QuickAIHelperWidget::default()));
        }
        widgets.extend::<Vec<Box<dyn SettingsWidget<View = Self>>>>(vec![
            Box::new(CLIAgentWidget::default()),
            Box::new(CLIAgentAutoToggleRichInputWidget::default()),
            Box::new(CLIAgentAutoOpenRichInputWidget::default()),
            Box::new(CLIAgentAutoDismissRichInputWidget::default()),
            Box::new(CLIAgentSubmitRichInputWidget::default()),
            Box::new(CLIAgentCommandsWidget),
            Box::new(CLIAgentToolbarLayoutWidget),
        ]);
        PageType::new_uncategorized(widgets, Some(PageTitle::new(PAGE_TITLE)))
    }

    fn create_cli_agent_dropdowns(
        ctx: &mut ViewContext<Self>,
    ) -> Vec<ViewHandle<Dropdown<CLIAgentsPageAction>>> {
        let entries: Vec<(String, CLIAgent)> = AISettings::as_ref(ctx)
            .cli_agent_footer_enabled_commands
            .value()
            .iter()
            .map(|(pattern, agent_value)| {
                (pattern.clone(), CLIAgent::from_serialized_name(agent_value))
            })
            .collect();

        entries
            .into_iter()
            .map(|(pattern_clone, current_agent)| {
                ctx.add_typed_action_view(move |ctx| {
                    let mut dropdown = Dropdown::new(ctx);
                    dropdown.set_top_bar_max_width(160.);
                    dropdown.set_menu_width(180., ctx);
                    dropdown.set_main_axis_size(MainAxisSize::Min, ctx);

                    let mut items: Vec<MenuItem<DropdownAction>> = Vec::new();

                    for agent in all::<CLIAgent>() {
                        if matches!(agent, CLIAgent::Unknown) {
                            continue;
                        }
                        let icon = agent.icon();
                        let mut fields = MenuItemFields::new(agent.display_name())
                            .with_on_select_action(DropdownAction::select_action_and_close(
                                CLIAgentsPageAction::SetCLIAgentForCommand {
                                    pattern: pattern_clone.clone(),
                                    agent: Some(agent),
                                },
                            ));
                        if let Some(icon) = icon {
                            fields = fields.with_icon(icon);
                        }
                        items.push(fields.into_item());
                    }

                    items.push(
                        MenuItemFields::new("Other")
                            .with_on_select_action(DropdownAction::select_action_and_close(
                                CLIAgentsPageAction::SetCLIAgentForCommand {
                                    pattern: pattern_clone.clone(),
                                    agent: None,
                                },
                            ))
                            .into_item(),
                    );

                    dropdown.set_rich_items(items, ctx);

                    dropdown.set_menu_header_text_override(|label| {
                        if label == "Other" {
                            "Select coding agent".to_string()
                        } else {
                            label.to_string()
                        }
                    });

                    let selected_name = if matches!(current_agent, CLIAgent::Unknown) {
                        "Other"
                    } else {
                        current_agent.display_name()
                    };
                    dropdown.set_selected_by_name(selected_name, ctx);

                    dropdown
                })
            })
            .collect()
    }
}

impl Entity for CLIAgentsPageView {
    type Event = CLIAgentsPageEvent;
}

impl View for CLIAgentsPageView {
    fn ui_name() -> &'static str {
        "CLIAgentsPage"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        self.page.render(self, app)
    }
}

pub enum CLIAgentsPageEvent {
    FocusModal,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CLIAgentsPageAction {
    ToggleCLIAgentToolbar,
    ToggleAutoToggleRichInput,
    ToggleAutoOpenRichInputOnCLIAgentStart,
    ToggleAutoDismissRichInputAfterSubmit,
    ToggleSubmitRichInputOnCtrlEnter,
    SetLocalAgentBackend(LocalAgentBackend),
    ToggleQuickAIHelper,
    /// Saves `backend`'s model for new conversations; empty is the agent's default.
    SetLocalAgentModel {
        backend: LocalAgentBackend,
        model: String,
    },
    /// Saves `backend`'s effort for new conversations; empty is the agent's default.
    SetLocalAgentEffort {
        backend: LocalAgentBackend,
        effort: String,
    },
    RemoveCLIAgentToolbarEnabledCommand(String),
    SetCLIAgentForCommand {
        pattern: String,
        agent: Option<CLIAgent>,
    },
    #[cfg(target_os = "macos")]
    CliAgentVersions(CliAgentVersionsAction),
}

impl TypedActionView for CLIAgentsPageView {
    type Action = CLIAgentsPageAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            CLIAgentsPageAction::ToggleCLIAgentToolbar => {
                match AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    settings
                        .should_render_cli_agent_footer
                        .toggle_and_save_value(ctx)
                }) {
                    Ok(new_value) => {
                        send_telemetry_from_ctx!(
                            TelemetryEvent::ToggleCLIAgentToolbarSetting {
                                is_enabled: new_value,
                            },
                            ctx
                        );
                    }
                    Err(e) => {
                        log::warn!("Failed to set value for CLI Agent Footer setting: {e:?}");
                    }
                }
                ctx.notify();
            }
            CLIAgentsPageAction::ToggleAutoToggleRichInput => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    report_if_error!(settings.auto_toggle_rich_input.toggle_and_save_value(ctx));
                });
                ctx.notify();
            }
            CLIAgentsPageAction::ToggleAutoOpenRichInputOnCLIAgentStart => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    report_if_error!(
                        settings
                            .auto_open_rich_input_on_cli_agent_start
                            .toggle_and_save_value(ctx)
                    );
                });
                ctx.notify();
            }
            CLIAgentsPageAction::ToggleAutoDismissRichInputAfterSubmit => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    report_if_error!(
                        settings
                            .auto_dismiss_rich_input_after_submit
                            .toggle_and_save_value(ctx)
                    );
                });
                ctx.notify();
            }
            CLIAgentsPageAction::ToggleSubmitRichInputOnCtrlEnter => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    report_if_error!(settings.submit_on_ctrl_enter.toggle_and_save_value(ctx));
                });
                ctx.notify();
            }
            CLIAgentsPageAction::SetLocalAgentBackend(backend) => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    report_if_error!(settings.local_agent_backend.set_value(*backend, ctx));
                });
                ctx.notify();
            }
            CLIAgentsPageAction::ToggleQuickAIHelper => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    report_if_error!(settings.quick_ai_helper_enabled.toggle_and_save_value(ctx));
                });
                ctx.notify();
            }
            CLIAgentsPageAction::SetLocalAgentModel { backend, model } => {
                let (_, effort) = AISettings::as_ref(ctx).local_agent_model_and_effort(*backend);
                // An effort the new model doesn't take goes back to the default.
                let reset_effort = !effort.is_empty()
                    && !LocalAgentModels::as_ref(ctx)
                        .catalog(*backend)
                        .is_effort_valid(model, effort);
                save_local_agent_choice(
                    *backend,
                    Some(model.clone()),
                    reset_effort.then(String::new),
                    ctx,
                );
                ctx.notify();
            }
            CLIAgentsPageAction::SetLocalAgentEffort { backend, effort } => {
                save_local_agent_choice(*backend, None, Some(effort.clone()), ctx);
                ctx.notify();
            }
            CLIAgentsPageAction::RemoveCLIAgentToolbarEnabledCommand(command) => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    settings.remove_cli_agent_footer_enabled_command(command, ctx);
                });
            }
            CLIAgentsPageAction::SetCLIAgentForCommand { pattern, agent } => {
                AISettings::handle(ctx).update(ctx, |settings, ctx| {
                    settings.set_cli_agent_for_command(pattern, *agent, ctx);
                });
            }
            #[cfg(target_os = "macos")]
            CLIAgentsPageAction::CliAgentVersions(action) => {
                super::cli_agent_versions::handle_action(action, ctx);
            }
        }
    }
}

impl SettingsPageMeta for CLIAgentsPageView {
    fn section() -> SettingsSection {
        SettingsSection::ThirdPartyCLIAgents
    }

    fn on_page_selected(&mut self, _allow_steal_focus: bool, ctx: &mut ViewContext<Self>) {
        #[cfg(target_os = "macos")]
        if FeatureFlag::LocalOnlyNoAccount.is_enabled() {
            CliAgentVersionsModel::handle(ctx).update(ctx, |model, ctx| model.check(false, ctx));
        }
        // Picks up a CLI installed or removed since the last lookup.
        if ctx.has_singleton_model::<LocalAIHelper>() {
            LocalAIHelper::handle(ctx).update(ctx, |helper, ctx| helper.detect(ctx));
        }
        if ctx.has_singleton_model::<LocalAgentModels>() {
            LocalAgentModels::handle(ctx).update(ctx, |models, ctx| models.refresh(ctx));
        }
    }

    fn should_render(&self, _ctx: &AppContext) -> bool {
        FeatureFlag::AgentMode.is_enabled()
    }

    fn update_filter(&mut self, query: &str, ctx: &mut ViewContext<Self>) -> MatchData {
        self.page.update_filter(query, ctx)
    }

    fn scroll_to_widget(&mut self, widget_id: &'static str) {
        self.page.scroll_to_widget(widget_id)
    }

    fn clear_highlighted_widget(&mut self) {
        self.page.clear_highlighted_widget();
    }
}

impl From<ViewHandle<CLIAgentsPageView>> for SettingsPageViewHandle {
    fn from(view_handle: ViewHandle<CLIAgentsPageView>) -> Self {
        SettingsPageViewHandle::CLIAgents(view_handle)
    }
}

pub fn init_actions_from_parent_view<T: Action + Clone>(
    app: &mut AppContext,
    context: &ContextPredicate,
    builder: fn(SettingsAction) -> T,
) {
    ToggleSettingActionPair::add_toggle_setting_action_pairs_as_bindings(
        vec![
            ToggleSettingActionPair::new(
                "coding agent toolbar",
                builder(SettingsAction::CLIAgents(
                    CLIAgentsPageAction::ToggleCLIAgentToolbar,
                )),
                context,
                flags::CLI_AGENT_FOOTER_ENABLED,
            )
            .with_group(bindings::BindingGroup::WarpAi),
        ],
        app,
    );
    ToggleSettingActionPair::add_toggle_setting_action_pairs_as_bindings(
        vec![
            ToggleSettingActionPair::new(
                "quick AI helper",
                builder(SettingsAction::CLIAgents(
                    CLIAgentsPageAction::ToggleQuickAIHelper,
                )),
                context,
                flags::QUICK_AI_HELPER_FLAG,
            )
            .with_group(bindings::BindingGroup::WarpAi)
            .with_enabled(|| FeatureFlag::LocalOnlyNoAccount.is_enabled()),
        ],
        app,
    );
    ToggleSettingActionPair::add_toggle_setting_action_pairs_as_bindings(
        vec![
            ToggleSettingActionPair::new(
                "auto show or hide Rich Input based on agent status",
                builder(SettingsAction::CLIAgents(
                    CLIAgentsPageAction::ToggleAutoToggleRichInput,
                )),
                &(context.clone() & id!(flags::CLI_AGENT_FOOTER_ENABLED)),
                flags::AUTO_TOGGLE_RICH_INPUT_FLAG,
            )
            .with_group(bindings::BindingGroup::WarpAi)
            .with_enabled(|| FeatureFlag::CLIAgentRichInput.is_enabled()),
            ToggleSettingActionPair::new(
                "auto open Rich Input when a coding agent session starts",
                builder(SettingsAction::CLIAgents(
                    CLIAgentsPageAction::ToggleAutoOpenRichInputOnCLIAgentStart,
                )),
                &(context.clone() & id!(flags::CLI_AGENT_FOOTER_ENABLED)),
                flags::AUTO_OPEN_RICH_INPUT_ON_CLI_AGENT_START_FLAG,
            )
            .with_group(bindings::BindingGroup::WarpAi)
            .with_enabled(|| FeatureFlag::CLIAgentRichInput.is_enabled()),
            ToggleSettingActionPair::new(
                "auto dismiss Rich Input after prompt submission",
                builder(SettingsAction::CLIAgents(
                    CLIAgentsPageAction::ToggleAutoDismissRichInputAfterSubmit,
                )),
                &(context.clone() & id!(flags::CLI_AGENT_FOOTER_ENABLED)),
                flags::AUTO_DISMISS_RICH_INPUT_AFTER_SUBMIT_FLAG,
            )
            .with_group(bindings::BindingGroup::WarpAi)
            .with_enabled(|| FeatureFlag::CLIAgentRichInput.is_enabled()),
        ],
        app,
    );
}

/// Widget id backing the `cli_agents` deeplink slug. Lives here alongside the
/// widget itself because the default `widget_id()` is the type's full path,
/// which changes whenever the widget moves modules.
#[cfg(not(target_family = "wasm"))]
pub fn cli_agent_settings_widget_id() -> &'static str {
    CLIAgentWidget::static_widget_id()
}

#[derive(Default)]
struct CLIAgentWidget {
    cli_agent_footer_toggle: SwitchStateHandle,
}

impl SettingsWidget for CLIAgentWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "third party cli coding agent claude codex gemini toolbar footer quick actions show"
    }

    fn render(
        &self,
        view: &Self::View,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let ai_settings = AISettings::as_ref(app);

        let cli_agent_footer_toggle = render_ai_setting_toggle::<ShouldRenderCLIAgentToolbar>(
            "Show coding agent toolbar",
            CLIAgentsPageAction::ToggleCLIAgentToolbar,
            *ai_settings.should_render_cli_agent_footer,
            true,
            self.cli_agent_footer_toggle.clone(),
            &view.local_only_icon_tooltip_states,
            app,
        );

        let description_fragments = vec![
            FormattedTextFragment::plain_text(
                "Show a toolbar with quick actions when running coding agents like ",
            ),
            FormattedTextFragment::inline_code("claude"),
            FormattedTextFragment::plain_text(", "),
            FormattedTextFragment::inline_code("codex"),
            FormattedTextFragment::plain_text(", or "),
            FormattedTextFragment::inline_code("gemini"),
            FormattedTextFragment::plain_text("."),
        ];

        let description = FormattedTextElement::new(
            FormattedText::new([FormattedTextLine::Line(description_fragments)]),
            appearance.ui_font_size(),
            appearance.ui_font_family(),
            appearance.monospace_font_family(),
            styles::description_font_color(true, app).into(),
            HighlightedHyperlink::default(),
        );

        Flex::column()
            .with_child(cli_agent_footer_toggle)
            .with_child(
                Container::new(description.finish())
                    .with_margin_top(styles::DESCRIPTION_NEGATIVE_MARGIN_OFFSET)
                    .with_margin_bottom(styles::DESCRIPTION_MARGIN_BOTTOM)
                    .with_margin_right(styles::TOGGLE_WIDTH_MARGIN)
                    .finish(),
            )
            .finish()
    }
}

fn should_render_cli_agent_detail(app: &AppContext) -> bool {
    *AISettings::as_ref(app).should_render_cli_agent_footer
}

fn should_render_cli_agent_rich_input(app: &AppContext) -> bool {
    should_render_cli_agent_detail(app) && FeatureFlag::CLIAgentRichInput.is_enabled()
}

/// The installed Claude Code, Claude ACP adapter and Codex versions, with updates and cleanup.
/// Only added to the page under `FeatureFlag::LocalOnlyNoAccount` on macOS.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct InstalledAgentsWidget {
    mouse_states: InstalledAgentsMouseStates,
}

#[cfg(target_os = "macos")]
impl SettingsWidget for InstalledAgentsWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "installed agents claude code codex version update upgrade adapter acp clean up old versions"
    }

    fn render(
        &self,
        _view: &Self::View,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        render_card_picker_row(
            render_body_item_label::<CLIAgentsPageAction>(
                "Installed agents".into(),
                None,
                None,
                LocalOnlyIconState::Hidden,
                ToggleState::Enabled,
                appearance,
            ),
            Some("The local CLIs Lazy Terminal runs agent conversations on."),
            render_installed_agents(
                CliAgentVersionsModel::as_ref(app),
                &self.mouse_states,
                CLIAgentsPageAction::CliAgentVersions,
                appearance,
            ),
            appearance,
        )
    }
}

/// Picks which local CLI runs agent conversations. Only added to the page
/// under `FeatureFlag::LocalOnlyNoAccount`.
#[derive(Default)]
struct LocalAgentBackendWidget {
    cards: CardPicker<2>,
}

impl SettingsWidget for LocalAgentBackendWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "agent backend local claude code codex cli run agent conversations"
    }

    fn render(
        &self,
        _view: &Self::View,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let current_backend = AISettings::as_ref(app).local_agent_backend();
        let options = LocalAgentBackend::ALL
            .into_iter()
            .map(|backend| {
                CardOption::new(
                    backend.display_name(),
                    agent_backend_illustration(appearance.theme(), backend),
                    CLIAgentsPageAction::SetLocalAgentBackend(backend),
                )
            })
            .collect();
        render_card_picker_row(
            render_body_item_label::<CLIAgentsPageAction>(
                "Agent backend".into(),
                None,
                None,
                LocalOnlyIconState::Hidden,
                ToggleState::Enabled,
                appearance,
            ),
            Some("Runs agent conversations on your local Claude Code or Codex CLI."),
            self.cards.render(
                options,
                selected_index(&LocalAgentBackend::ALL, &current_backend),
                true,
                appearance,
            ),
            appearance,
        )
    }
}

/// The Model and Effort each local agent starts new conversations with. Only added to the page
/// under `FeatureFlag::LocalOnlyNoAccount`.
struct LocalAgentModelsWidget;

impl SettingsWidget for LocalAgentModelsWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "model effort reasoning thinking claude code codex opus sonnet haiku gpt local agent"
    }

    fn render(
        &self,
        view: &Self::View,
        appearance: &Appearance,
        _app: &AppContext,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let muted = internal_colors::text_sub(theme, theme.surface_1());
        let text = |text: &str, size: f32, color| {
            Text::new(text.to_owned(), appearance.ui_font_family(), size)
                .with_color(color)
                .finish()
        };
        let labelled = |label: &str, dropdown: &ViewHandle<Dropdown<CLIAgentsPageAction>>| {
            Container::new(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Container::new(text(label, QUICK_AI_HELPER_BODY_FONT_SIZE, muted))
                            .with_margin_right(6.)
                            .finish(),
                    )
                    .with_child(ChildView::new(dropdown).finish())
                    .finish(),
            )
            .with_margin_left(QUICK_AI_HELPER_CARD_PADDING)
            .finish()
        };

        let mut rows = Flex::column();
        for (index, dropdowns) in view.local_model_dropdowns.iter().enumerate() {
            let name = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Container::new(agent_logo(
                        theme,
                        dropdowns.backend,
                        QUICK_AI_HELPER_LOGO_DIAMETER,
                    ))
                    .with_margin_right(QUICK_AI_HELPER_CARD_PADDING)
                    .finish(),
                )
                .with_child(text(
                    dropdowns.backend.display_name(),
                    LOCAL_MODEL_NAME_FONT_SIZE,
                    theme.active_ui_text_color().into_solid(),
                ))
                .finish();
            let row = Flex::row()
                .with_main_axis_size(MainAxisSize::Max)
                .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(Shrinkable::new(1., name).finish())
                .with_child(labelled("Model", &dropdowns.model))
                .with_child(labelled("Effort", &dropdowns.effort))
                .finish();
            let mut row = Container::new(row);
            if index > 0 {
                row = row
                    .with_margin_top(QUICK_AI_HELPER_CARD_PADDING)
                    .with_padding_top(QUICK_AI_HELPER_CARD_PADDING)
                    .with_border(Border::top(1.).with_border_fill(theme.outline()));
            }
            rows.add_child(row.finish());
        }
        let card = Container::new(rows.finish())
            .with_uniform_padding(QUICK_AI_HELPER_CARD_PADDING)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_border(Border::all(1.).with_border_fill(theme.outline()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(
                QUICK_AI_HELPER_CARD_CORNER_RADIUS,
            )))
            .finish();

        render_card_picker_row(
            render_body_item_label::<CLIAgentsPageAction>(
                "Model and effort".into(),
                None,
                None,
                LocalOnlyIconState::Hidden,
                ToggleState::Enabled,
                appearance,
            ),
            Some("Applies to new conversations."),
            card,
            appearance,
        )
    }
}

/// A selector entry: what it saves and how it reads.
#[derive(Debug, PartialEq, Eq)]
struct LocalModelChoice {
    value: String,
    label: String,
    description: String,
}

impl LocalModelChoice {
    fn new(value: &str, label: &str, description: &str) -> Self {
        Self {
            value: value.to_owned(),
            label: label.to_owned(),
            description: description.to_owned(),
        }
    }

    fn agent_default() -> Self {
        Self::new("", "Default", "The agent's own default")
    }

    /// Stands in for a saved value the agent no longer offers. Choosing it saves the default.
    fn unavailable(saved: &str) -> Self {
        Self {
            value: saved.to_owned(),
            label: UNAVAILABLE_CHOICE_LABEL.to_owned(),
            description: saved.to_owned(),
        }
    }
}

/// The Model selector's entries: the default, the catalog's models, and the saved model when
/// the agent no longer offers it.
fn local_model_choices(catalog: &ModelCatalog, saved: &str) -> Vec<LocalModelChoice> {
    let mut choices = vec![LocalModelChoice::agent_default()];
    choices.extend(
        catalog
            .models
            .iter()
            .map(|model| LocalModelChoice::new(&model.value, &model.label, &model.description)),
    );
    if !saved.is_empty() && catalog.model(saved).is_none() {
        choices.push(LocalModelChoice::unavailable(saved));
    }
    choices
}

/// The Effort selector's entries for `model`: the default, the efforts it takes, and the saved
/// effort when it doesn't take that one.
fn local_effort_choices(catalog: &ModelCatalog, model: &str, saved: &str) -> Vec<LocalModelChoice> {
    let mut choices = vec![LocalModelChoice::agent_default()];
    choices.extend(
        catalog
            .efforts_for(model)
            .iter()
            .map(|effort| LocalModelChoice::new(&effort.value, &effort.label, "")),
    );
    if !saved.is_empty() && !catalog.is_effort_valid(model, saved) {
        choices.push(LocalModelChoice::unavailable(saved));
    }
    choices
}

/// The index of the entry for `saved`, the unavailable stand-in included.
fn selected_choice(choices: &[LocalModelChoice], saved: &str) -> usize {
    choices
        .iter()
        .position(|choice| choice.value == saved)
        .unwrap_or_default()
}

fn choice_items(
    choices: &[LocalModelChoice],
    action: impl Fn(String) -> CLIAgentsPageAction,
) -> Vec<MenuItem<DropdownAction>> {
    choices
        .iter()
        .map(|choice| {
            // The unavailable stand-in saves the default when chosen.
            let value = if choice.label == UNAVAILABLE_CHOICE_LABEL {
                String::new()
            } else {
                choice.value.clone()
            };
            let fields = if choice.description.is_empty() {
                MenuItemFields::new(choice.label.as_str())
            } else {
                MenuItemFields::new_with_stacked_label(
                    choice.label.as_str(),
                    choice.description.as_str(),
                )
            };
            fields
                .with_on_select_action(DropdownAction::select_action_and_close(action(value)))
                .into_item()
        })
        .collect()
}

/// Saves `backend`'s model and/or effort, leaving a `None` one as it is.
fn save_local_agent_choice(
    backend: LocalAgentBackend,
    model: Option<String>,
    effort: Option<String>,
    ctx: &mut ViewContext<CLIAgentsPageView>,
) {
    AISettings::handle(ctx).update(ctx, |settings, ctx| match backend {
        LocalAgentBackend::Claude => {
            if let Some(model) = model {
                report_if_error!(settings.local_claude_model.set_value(model, ctx));
            }
            if let Some(effort) = effort {
                report_if_error!(settings.local_claude_effort.set_value(effort, ctx));
            }
        }
        LocalAgentBackend::Codex => {
            if let Some(model) = model {
                report_if_error!(settings.local_codex_model.set_value(model, ctx));
            }
            if let Some(effort) = effort {
                report_if_error!(settings.local_codex_effort.set_value(effort, ctx));
            }
        }
    });
}

/// Turns the local AI helper on or off. Only added to the page under
/// `FeatureFlag::LocalOnlyNoAccount`.
#[derive(Default)]
struct QuickAIHelperWidget {
    toggle: SwitchStateHandle,
}

impl SettingsWidget for QuickAIHelperWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "quick ai helper small model haiku luna next command hints suggestions command search commit message pull request"
    }

    fn render(
        &self,
        _view: &Self::View,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let ai_settings = AISettings::as_ref(app);
        let backend = ai_settings.local_agent_backend();
        let installed_cli = LocalAIHelper::installed_cli(backend, app);
        let cli = installed_cli.unwrap_or(LocalHelperCli::for_backend(backend));
        let theme = appearance.theme();
        let muted = internal_colors::text_sub(theme, theme.surface_1());
        let line = |text: String, color| {
            Text::new(
                text,
                appearance.ui_font_family(),
                QUICK_AI_HELPER_BODY_FONT_SIZE,
            )
            .with_color(color)
            .finish()
        };
        let spaced = |element| {
            Container::new(element)
                .with_margin_top(QUICK_AI_HELPER_LINE_SPACING)
                .finish()
        };

        let mut body = Flex::column()
            .with_child(line(
                format!(
                    "Powers next-command hints, command search and commit messages with {}.",
                    cli.model_display_name()
                ),
                theme.active_ui_text_color().into_solid(),
            ))
            .with_child(spaced(line(
                format!(
                    "Runs on your {} subscription; context like recent commands is sent to {}.",
                    cli.subscription_name(),
                    cli.vendor_name()
                ),
                muted,
            )));
        if installed_cli.is_none() {
            body.add_child(spaced(line(
                "Install Claude Code or Codex to use it.".to_owned(),
                muted,
            )));
        }

        let row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Container::new(agent_logo(
                    theme,
                    cli.backend(),
                    QUICK_AI_HELPER_LOGO_DIAMETER,
                ))
                .with_margin_right(QUICK_AI_HELPER_CARD_PADDING)
                .finish(),
            )
            .with_child(Shrinkable::new(1., body.finish()).finish())
            .with_child(
                Container::new(render_ai_feature_switch(
                    self.toggle.clone(),
                    *ai_settings.quick_ai_helper_enabled,
                    true,
                    CLIAgentsPageAction::ToggleQuickAIHelper,
                    app,
                ))
                .with_margin_left(QUICK_AI_HELPER_CARD_PADDING)
                .finish(),
            )
            .finish();
        let card = Container::new(row)
            .with_uniform_padding(QUICK_AI_HELPER_CARD_PADDING)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_border(Border::all(1.).with_border_fill(theme.outline()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(
                QUICK_AI_HELPER_CARD_CORNER_RADIUS,
            )))
            .finish();

        render_card_picker_row(
            render_body_item_label::<CLIAgentsPageAction>(
                "Quick AI helper".into(),
                None,
                None,
                LocalOnlyIconState::Hidden,
                ToggleState::Enabled,
                appearance,
            ),
            None,
            card,
            appearance,
        )
    }
}

#[derive(Default)]
struct CLIAgentAutoToggleRichInputWidget {
    toggle: SwitchStateHandle,
    info_tooltip: MouseStateHandle,
}

impl SettingsWidget for CLIAgentAutoToggleRichInputWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "third party cli coding agent rich input auto show hide status plugin"
    }

    fn should_render(&self, app: &AppContext) -> bool {
        should_render_cli_agent_rich_input(app)
    }

    fn render(
        &self,
        view: &Self::View,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        if !self.should_render(app) {
            return Empty::new().finish();
        }

        let label = render_body_item_label::<CLIAgentsPageAction>(
            "Auto show/hide Rich Input based on agent status".into(),
            Some(styles::header_font_color(true, app)),
            Some(AdditionalInfo {
                mouse_state: self.info_tooltip.clone(),
                on_click_action: None,
                secondary_text: None,
                tooltip_override_text: Some(
                    "Requires the Warp plugin for your coding agent".to_owned(),
                ),
            }),
            LocalOnlyIconState::for_setting(
                AutoToggleRichInput::storage_key(),
                AutoToggleRichInput::sync_to_cloud(),
                &mut view.local_only_icon_tooltip_states.borrow_mut(),
                app,
            ),
            ToggleState::Enabled,
            appearance,
        );

        build_toggle_element(
            label,
            render_ai_feature_switch(
                self.toggle.clone(),
                *AISettings::as_ref(app).auto_toggle_rich_input,
                true,
                CLIAgentsPageAction::ToggleAutoToggleRichInput,
                app,
            ),
            appearance,
            None,
        )
    }
}

#[derive(Default)]
struct CLIAgentAutoOpenRichInputWidget {
    toggle: SwitchStateHandle,
}

impl SettingsWidget for CLIAgentAutoOpenRichInputWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "third party cli coding agent rich input auto open session start"
    }

    fn should_render(&self, app: &AppContext) -> bool {
        should_render_cli_agent_rich_input(app)
    }

    fn render(
        &self,
        view: &Self::View,
        _appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        if !self.should_render(app) {
            return Empty::new().finish();
        }

        render_ai_setting_toggle::<AutoOpenRichInputOnCLIAgentStart>(
            "Auto open Rich Input when a coding agent session starts",
            CLIAgentsPageAction::ToggleAutoOpenRichInputOnCLIAgentStart,
            *AISettings::as_ref(app).auto_open_rich_input_on_cli_agent_start,
            true,
            self.toggle.clone(),
            &view.local_only_icon_tooltip_states,
            app,
        )
    }
}

#[derive(Default)]
struct CLIAgentAutoDismissRichInputWidget {
    toggle: SwitchStateHandle,
}

impl SettingsWidget for CLIAgentAutoDismissRichInputWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "third party cli coding agent rich input auto dismiss prompt submission"
    }

    fn should_render(&self, app: &AppContext) -> bool {
        should_render_cli_agent_rich_input(app)
    }

    fn render(
        &self,
        view: &Self::View,
        _appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        if !self.should_render(app) {
            return Empty::new().finish();
        }

        render_ai_setting_toggle::<AutoDismissRichInputAfterSubmit>(
            "Auto dismiss Rich Input after prompt submission",
            CLIAgentsPageAction::ToggleAutoDismissRichInputAfterSubmit,
            *AISettings::as_ref(app).auto_dismiss_rich_input_after_submit,
            true,
            self.toggle.clone(),
            &view.local_only_icon_tooltip_states,
            app,
        )
    }
}

#[derive(Default)]
struct CLIAgentSubmitRichInputWidget {
    toggle: SwitchStateHandle,
}

impl SettingsWidget for CLIAgentSubmitRichInputWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "third party cli coding agent rich input submit ctrl enter newline"
    }

    fn should_render(&self, app: &AppContext) -> bool {
        should_render_cli_agent_rich_input(app)
    }

    fn render(
        &self,
        view: &Self::View,
        _appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        if !self.should_render(app) {
            return Empty::new().finish();
        }

        render_ai_setting_toggle::<SubmitRichInputOnCtrlEnter>(
            "Submit Rich Input with Ctrl+Enter",
            CLIAgentsPageAction::ToggleSubmitRichInputOnCtrlEnter,
            *AISettings::as_ref(app).submit_on_ctrl_enter,
            true,
            self.toggle.clone(),
            &view.local_only_icon_tooltip_states,
            app,
        )
    }
}

struct CLIAgentCommandsWidget;

impl SettingsWidget for CLIAgentCommandsWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "third party cli coding agent claude codex gemini toolbar commands regex patterns"
    }

    fn should_render(&self, app: &AppContext) -> bool {
        should_render_cli_agent_detail(app)
    }

    fn render(
        &self,
        view: &Self::View,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        if !self.should_render(app) {
            return Empty::new().finish();
        }

        let mut list_column = Flex::column();
        list_column.add_child(
            appearance
                .ui_builder()
                .span("Commands that enable the toolbar".to_string())
                .with_style(UiComponentStyles {
                    font_size: Some(CONTENT_FONT_SIZE),
                    ..Default::default()
                })
                .build()
                .finish(),
        );
        list_column.add_child(ChildView::new(&view.cli_agent_footer_command_editor).finish());

        let background = appearance.theme().surface_1();
        let font_color = appearance.theme().foreground();
        let items: Vec<_> = AISettings::as_ref(app)
            .cli_agent_footer_enabled_commands
            .value()
            .keys()
            .cloned()
            .collect();
        let len = items.len();
        for (rev_i, pattern) in items.iter().rev().enumerate() {
            let original_i = len - 1 - rev_i;
            let remove_action =
                CLIAgentsPageAction::RemoveCLIAgentToolbarEnabledCommand(pattern.clone());
            let mouse_state = view
                .cli_agent_footer_command_mouse_state_handles
                .get(original_i)
                .cloned()
                .unwrap_or_default();

            let remove_button = appearance
                .ui_builder()
                .close_button(16., mouse_state)
                .build()
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(remove_action.clone());
                })
                .finish();

            let label = appearance
                .ui_builder()
                .wrappable_text(pattern.clone(), true)
                .with_style(UiComponentStyles {
                    font_color: Some(font_color.into_solid()),
                    font_family_id: Some(appearance.monospace_font_family()),
                    font_size: Some(appearance.ui_font_size()),
                    ..Default::default()
                })
                .build()
                .finish();

            let mut right_side = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
            if let Some(dropdown_handle) = view
                .cli_agent_footer_command_agent_dropdowns
                .get(original_i)
            {
                right_side.add_child(
                    Container::new(ChildView::new(dropdown_handle).finish())
                        .with_margin_right(8.)
                        .finish(),
                );
            }
            right_side.add_child(remove_button);

            let row = Container::new(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_main_axis_size(MainAxisSize::Max)
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_children([Shrinkable::new(1., label).finish(), right_side.finish()])
                    .finish(),
            )
            .with_background(background)
            .with_horizontal_padding(8.)
            .with_vertical_padding(4.)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
            .with_margin_bottom(4.)
            .finish();

            list_column.add_child(row);
        }

        let description = appearance
            .ui_builder()
            .paragraph("Add regex patterns to show the coding agent toolbar for matching commands.")
            .with_style(UiComponentStyles {
                font_size: Some(appearance.ui_font_size()),
                font_color: Some(styles::description_font_color(true, app).into()),
                margin: Some(
                    Coords::default()
                        .top(4.)
                        .bottom(styles::DESCRIPTION_MARGIN_BOTTOM)
                        .right(styles::TOGGLE_WIDTH_MARGIN),
                ),
                ..Default::default()
            })
            .build()
            .finish();

        Flex::column()
            .with_child(list_column.finish())
            .with_child(description)
            .finish()
    }
}

struct CLIAgentToolbarLayoutWidget;

impl SettingsWidget for CLIAgentToolbarLayoutWidget {
    type View = CLIAgentsPageView;

    fn search_terms(&self) -> &str {
        "third party cli coding agent toolbar layout chip chips rearrange re-arrange"
    }

    fn should_render(&self, app: &AppContext) -> bool {
        should_render_cli_agent_detail(app) && FeatureFlag::AgentToolbarEditor.is_enabled()
    }

    fn render(
        &self,
        view: &Self::View,
        appearance: &Appearance,
        app: &AppContext,
    ) -> Box<dyn Element> {
        if !self.should_render(app) {
            return Empty::new().finish();
        }

        render_toolbar_layout_editor(&view.cli_agent_toolbar_inline_editor, appearance)
    }
}

#[cfg(test)]
#[path = "cli_agents_page_tests.rs"]
mod tests;
