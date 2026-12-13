//! Renders the installed agents' cards, the restart banner and the check footer.

use std::path::Path;

use pathfinder_geometry::vector::vec2f;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::theme::color::internal_colors;
use warpui::Action;
use warpui::elements::{
    Border, ChildAnchor, Container, CornerRadius, CrossAxisAlignment, Element, Flex, Hoverable,
    MainAxisAlignment, MainAxisSize, MouseStateHandle, OffsetPositioning, ParentAnchor,
    ParentElement, ParentOffsetBounds, Radius, Shrinkable, Stack, Text,
};
use warpui::fonts::{Properties, Weight};
use warpui::ui_components::button::ButtonVariant;
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};

use super::probe::{format_bytes, format_elapsed};
use super::{
    CleanupCandidate, CleanupState, CliAgentVersionsAction, CliAgentVersionsModel, Component,
    ComponentState, ComponentStatus, InstallSource, RestartNotice, StatusTone, status_label,
    update_command,
};
use crate::settings::LocalAgentBackend;
use crate::settings_view::visual_options::agent_logo;

const CARD_CORNER_RADIUS: f32 = 8.;
const CARD_PADDING: f32 = 12.;
const CARD_SPACING: f32 = 8.;
const LOGO_DIAMETER: f32 = 28.;
const NAME_FONT_SIZE: f32 = 14.;
const BODY_FONT_SIZE: f32 = 12.;
const BUTTON_FONT_SIZE: f32 = 12.;
const ROW_SPACING: f32 = 6.;
const ITEM_SPACING: f32 = 8.;

/// The section's mouse states, created once with the owning widget.
#[derive(Default)]
pub struct InstalledAgentsMouseStates {
    update: [MouseStateHandle; 3],
    retry: [MouseStateHandle; 3],
    copy_install: [MouseStateHandle; 3],
    error_tooltip: [MouseStateHandle; 3],
    open_chatgpt: MouseStateHandle,
    clean_up: MouseStateHandle,
    cancel_cleanup: MouseStateHandle,
    confirm_cleanup: MouseStateHandle,
    restart: MouseStateHandle,
    check_now: MouseStateHandle,
}

fn index(component: Component) -> usize {
    match component {
        Component::Claude => 0,
        Component::ClaudeAdapter => 1,
        Component::Codex => 2,
    }
}

/// Everything rendering needs besides the model.
struct Renderer<'a, A> {
    appearance: &'a Appearance,
    mouse: &'a InstalledAgentsMouseStates,
    wrap: fn(CliAgentVersionsAction) -> A,
}

/// The Claude Code and Codex cards, the restart banner after an update, and the "last checked"
/// footer. Actions are dispatched through `wrap`.
pub fn render_installed_agents<A: Action + Clone>(
    model: &CliAgentVersionsModel,
    mouse: &InstalledAgentsMouseStates,
    wrap: fn(CliAgentVersionsAction) -> A,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let renderer = Renderer {
        appearance,
        mouse,
        wrap,
    };
    let mut column = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
    column.add_child(renderer.claude_card(model));
    column.add_child(
        Container::new(renderer.codex_card(model))
            .with_margin_top(CARD_SPACING)
            .finish(),
    );
    if let Some(notice) = model.restart_notice() {
        column.add_child(
            Container::new(renderer.restart_banner(notice))
                .with_margin_top(CARD_SPACING)
                .finish(),
        );
    }
    column.add_child(
        Container::new(renderer.footer(model))
            .with_margin_top(ROW_SPACING)
            .finish(),
    );
    column.finish()
}

impl<A: Action + Clone> Renderer<'_, A> {
    fn claude_card(&self, model: &CliAgentVersionsModel) -> Box<dyn Element> {
        let claude = model.state(Component::Claude);
        let mut body = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        body.add_child(self.header_row(Component::Claude, claude));
        if let Some(detail) = detail_text(claude) {
            body.add_child(self.spaced(self.muted(detail)));
        }
        body.add_child(self.spaced(self.adapter_row(model.state(Component::ClaudeAdapter))));
        let mut card = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        card.add_child(self.with_logo(LocalAgentBackend::Claude, body.finish()));
        if let Some(cleanup) = self.cleanup_row(model.cleanup()) {
            card.add_child(
                Container::new(
                    Container::new(cleanup)
                        .with_padding_top(ITEM_SPACING)
                        .finish(),
                )
                .with_margin_top(ITEM_SPACING)
                .with_border(Border::top(1.).with_border_fill(self.appearance.theme().outline()))
                .finish(),
            );
        }
        self.card(card.finish())
    }

    fn codex_card(&self, model: &CliAgentVersionsModel) -> Box<dyn Element> {
        let codex = model.state(Component::Codex);
        let mut body = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        body.add_child(self.header_row(Component::Codex, codex));
        if codex.source == InstallSource::ChatGptBundle
            && codex.status == ComponentStatus::ExternallyManaged
        {
            body.add_child(self.spaced(self.spread(
                self.muted("Updates arrive with the ChatGPT app".to_owned()),
                self.button(
                    "Open ChatGPT",
                    ButtonVariant::Secondary,
                    self.mouse.open_chatgpt.clone(),
                    Some(CliAgentVersionsAction::OpenChatGpt),
                ),
            )));
        } else if let Some(detail) = detail_text(codex) {
            body.add_child(self.spaced(self.muted(detail)));
        }
        self.card(self.with_logo(LocalAgentBackend::Codex, body.finish()))
    }

    /// The agent's name on the left; its version, status and action on the right.
    fn header_row(&self, component: Component, state: &ComponentState) -> Box<dyn Element> {
        let theme = self.appearance.theme();
        let name = Text::new(
            component.display_name(),
            self.appearance.ui_font_family(),
            NAME_FONT_SIZE,
        )
        .soft_wrap(false)
        .with_color(theme.active_ui_text_color().into_solid())
        .with_style(Properties::default().weight(Weight::Semibold))
        .finish();
        self.spread(name, self.status_cluster(component, state))
    }

    /// The adapter sub-row: a muted label, then the same cluster as a header.
    fn adapter_row(&self, state: &ComponentState) -> Box<dyn Element> {
        let label = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Container::new(self.muted("ACP adapter".to_owned()))
                    .with_margin_right(ITEM_SPACING)
                    .finish(),
            )
            .with_child(self.mono(Component::ClaudeAdapter.display_name().to_owned()))
            .finish();
        self.spread(label, self.status_cluster(Component::ClaudeAdapter, state))
    }

    fn status_cluster(&self, component: Component, state: &ComponentState) -> Box<dyn Element> {
        let mut row = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        let shows_version = !matches!(
            state.status,
            ComponentStatus::UpdateAvailable { .. } | ComponentStatus::Updated { .. }
        );
        if let (true, Some(installed)) = (shows_version, &state.installed) {
            row.add_child(self.gap(self.mono(installed.to_string())));
        }
        row.add_child(self.status(component, state));
        match &state.status {
            ComponentStatus::UpdateAvailable { .. }
                if update_command(component, state.source).is_some() =>
            {
                row.add_child(self.leading_gap(self.button(
                    "Update",
                    ButtonVariant::Accent,
                    self.mouse.update[index(component)].clone(),
                    Some(CliAgentVersionsAction::Update(component)),
                )));
            }
            ComponentStatus::Updating => {
                row.add_child(self.leading_gap(self.button(
                    "Update",
                    ButtonVariant::Accent,
                    self.mouse.update[index(component)].clone(),
                    None,
                )));
            }
            ComponentStatus::Error(_) => {
                row.add_child(self.leading_gap(self.button(
                    "Retry",
                    ButtonVariant::Secondary,
                    self.mouse.retry[index(component)].clone(),
                    Some(CliAgentVersionsAction::CheckNow),
                )));
            }
            ComponentStatus::NotInstalled => {
                row.add_child(self.leading_gap(self.mono(component.install_command().to_owned())));
                row.add_child(self.leading_gap(self.button(
                    "Copy",
                    ButtonVariant::Link,
                    self.mouse.copy_install[index(component)].clone(),
                    Some(CliAgentVersionsAction::CopyInstallCommand(component)),
                )));
            }
            ComponentStatus::Checking
            | ComponentStatus::UpToDate
            | ComponentStatus::UpdateAvailable { .. }
            | ComponentStatus::Updated { .. }
            | ComponentStatus::ExternallyManaged => {}
        }
        row.finish()
    }

    fn status(&self, component: Component, state: &ComponentState) -> Box<dyn Element> {
        let theme = self.appearance.theme();
        let label = status_label(state);
        let color = match label.tone {
            StatusTone::Muted => self.muted_color(),
            StatusTone::Positive => theme.ui_green_color(),
            StatusTone::Accent => theme.accent().into_solid(),
            StatusTone::Error => theme.ui_error_color(),
        };
        let text = Text::new(label.text, self.appearance.ui_font_family(), BODY_FONT_SIZE)
            .soft_wrap(false)
            .with_color(color)
            .finish();
        match &state.status {
            ComponentStatus::UpToDate => Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Container::new(
                        Text::new("●", self.appearance.ui_font_family(), BODY_FONT_SIZE - 2.)
                            .soft_wrap(false)
                            .with_color(theme.ui_green_color())
                            .finish(),
                    )
                    .with_margin_right(4.)
                    .finish(),
                )
                .with_child(text)
                .finish(),
            ComponentStatus::Error(failure) => {
                let detail = failure.detail.clone();
                let ui_builder = self.appearance.ui_builder().clone();
                Hoverable::new(
                    self.mouse.error_tooltip[index(component)].clone(),
                    move |state| {
                        let mut stack = Stack::new().with_child(Shrinkable::new(1., text).finish());
                        if state.is_hovered() && !detail.is_empty() {
                            stack.add_positioned_overlay_child(
                                ui_builder.tool_tip(detail.clone()).build().finish(),
                                OffsetPositioning::offset_from_parent(
                                    vec2f(0., 4.),
                                    ParentOffsetBounds::Unbounded,
                                    ParentAnchor::BottomRight,
                                    ChildAnchor::TopRight,
                                ),
                            );
                        }
                        stack.finish()
                    },
                )
                .finish()
            }
            ComponentStatus::Checking
            | ComponentStatus::UpdateAvailable { .. }
            | ComponentStatus::Updating
            | ComponentStatus::Updated { .. }
            | ComponentStatus::NotInstalled
            | ComponentStatus::ExternallyManaged => text,
        }
    }

    fn cleanup_row(&self, cleanup: &CleanupState) -> Option<Box<dyn Element>> {
        let theme = self.appearance.theme();
        match cleanup {
            CleanupState::Unknown => None,
            CleanupState::Idle(candidates) => {
                let reclaimable = reclaimable_bytes(candidates);
                if reclaimable == 0 {
                    return None;
                }
                let summary = format!(
                    "{} · {}",
                    older_versions(candidates.len()),
                    format_bytes(reclaimable)
                );
                let mut text = Flex::column()
                    .with_child(self.body(summary, theme.active_ui_text_color().into_solid()));
                text.add_child(
                    Container::new(self.muted(version_list(candidates)))
                        .with_margin_top(2.)
                        .finish(),
                );
                Some(self.spread(
                    text.finish(),
                    self.button(
                        "Clean up",
                        ButtonVariant::Secondary,
                        self.mouse.clean_up.clone(),
                        Some(CliAgentVersionsAction::StartCleanup),
                    ),
                ))
            }
            CleanupState::Confirming(candidates) => {
                let question = format!(
                    "Delete {} ({})? This can't be undone.",
                    older_versions(candidates.len()),
                    format_bytes(reclaimable_bytes(candidates))
                );
                let buttons = Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(self.button(
                        "Cancel",
                        ButtonVariant::Secondary,
                        self.mouse.cancel_cleanup.clone(),
                        Some(CliAgentVersionsAction::CancelCleanup),
                    ))
                    .with_child(self.leading_gap(self.button(
                        "Delete",
                        ButtonVariant::Error,
                        self.mouse.confirm_cleanup.clone(),
                        Some(CliAgentVersionsAction::ConfirmCleanup),
                    )))
                    .finish();
                Some(self.spread(
                    self.body(question, theme.active_ui_text_color().into_solid()),
                    buttons,
                ))
            }
            CleanupState::Deleting => Some(self.muted("Deleting old versions…".to_owned())),
            CleanupState::Finished(report) => {
                let mut text = format!("Freed {}", format_bytes(report.freed_bytes));
                if !report.skipped.is_empty() {
                    text.push_str(&format!(" · kept {}", report.skipped.join("; ")));
                }
                Some(self.body(text, theme.ui_green_color()))
            }
            CleanupState::Failed(message) => {
                Some(self.body(message.clone(), theme.ui_error_color()))
            }
        }
    }

    fn restart_banner(&self, notice: &RestartNotice) -> Box<dyn Element> {
        let theme = self.appearance.theme();
        let content = if notice.session_open {
            self.spread(
                self.body(
                    "Restart Lazy Terminal so open agent sessions use the new version".to_owned(),
                    theme.active_ui_text_color().into_solid(),
                ),
                self.button(
                    "Restart now",
                    ButtonVariant::Accent,
                    self.mouse.restart.clone(),
                    Some(CliAgentVersionsAction::RestartNow),
                ),
            )
        } else {
            self.body(
                format!(
                    "New sessions will use {} {}",
                    notice.component.display_name(),
                    notice.version
                ),
                theme.active_ui_text_color().into_solid(),
            )
        };
        Container::new(content)
            .with_uniform_padding(CARD_PADDING)
            .with_background(internal_colors::fg_overlay_2(theme))
            .with_border(Border::all(1.).with_border_fill(theme.accent()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(CARD_CORNER_RADIUS)))
            .finish()
    }

    fn footer(&self, model: &CliAgentVersionsModel) -> Box<dyn Element> {
        let status = if model.is_checking() {
            "Checking…".to_owned()
        } else {
            match model.last_checked() {
                Some(checked) => format!("Last checked {}", format_elapsed(checked.elapsed())),
                None => "Not checked yet".to_owned(),
            }
        };
        let check_now = self.button(
            "Check now",
            ButtonVariant::Link,
            self.mouse.check_now.clone(),
            (!model.is_checking()).then_some(CliAgentVersionsAction::CheckNow),
        );
        Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_main_axis_alignment(MainAxisAlignment::End)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(self.muted(format!("{status} ·")))
            .with_child(Container::new(check_now).with_margin_left(4.).finish())
            .finish()
    }

    fn card(&self, content: Box<dyn Element>) -> Box<dyn Element> {
        let theme = self.appearance.theme();
        Container::new(content)
            .with_uniform_padding(CARD_PADDING)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_border(Border::all(1.).with_border_fill(theme.outline()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(CARD_CORNER_RADIUS)))
            .finish()
    }

    fn with_logo(&self, backend: LocalAgentBackend, body: Box<dyn Element>) -> Box<dyn Element> {
        Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_child(
                Container::new(agent_logo(self.appearance.theme(), backend, LOGO_DIAMETER))
                    .with_margin_right(CARD_PADDING)
                    .finish(),
            )
            .with_child(Shrinkable::new(1., body).finish())
            .finish()
    }

    /// `left` and `right` at either end of a full-width row.
    fn spread(&self, left: Box<dyn Element>, right: Box<dyn Element>) -> Box<dyn Element> {
        Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(Shrinkable::new(1., left).finish())
            .with_child(right)
            .finish()
    }

    fn spaced(&self, element: Box<dyn Element>) -> Box<dyn Element> {
        Container::new(element)
            .with_margin_top(ROW_SPACING)
            .finish()
    }

    fn gap(&self, element: Box<dyn Element>) -> Box<dyn Element> {
        Container::new(element)
            .with_margin_right(ITEM_SPACING)
            .finish()
    }

    fn leading_gap(&self, element: Box<dyn Element>) -> Box<dyn Element> {
        Container::new(element)
            .with_margin_left(ITEM_SPACING)
            .finish()
    }

    fn muted_color(&self) -> pathfinder_color::ColorU {
        let theme = self.appearance.theme();
        internal_colors::text_sub(theme, theme.surface_1())
    }

    fn body(&self, text: String, color: pathfinder_color::ColorU) -> Box<dyn Element> {
        Text::new(text, self.appearance.ui_font_family(), BODY_FONT_SIZE)
            .with_color(color)
            .finish()
    }

    fn muted(&self, text: String) -> Box<dyn Element> {
        self.body(text, self.muted_color())
    }

    fn mono(&self, text: String) -> Box<dyn Element> {
        Text::new(
            text,
            self.appearance.monospace_font_family(),
            BODY_FONT_SIZE,
        )
        .soft_wrap(false)
        .with_color(self.appearance.theme().active_ui_text_color().into_solid())
        .finish()
    }

    /// A button that dispatches `action` when clicked, or a disabled one without an action.
    fn button(
        &self,
        label: &str,
        variant: ButtonVariant,
        mouse_state: MouseStateHandle,
        action: Option<CliAgentVersionsAction>,
    ) -> Box<dyn Element> {
        let button = self
            .appearance
            .ui_builder()
            .button(variant, mouse_state)
            .with_text_label(label.to_owned())
            .with_style(UiComponentStyles {
                font_size: Some(BUTTON_FONT_SIZE),
                padding: Some(Coords::uniform(4.).left(10.).right(10.)),
                ..Default::default()
            });
        match action {
            Some(action) => {
                let action = (self.wrap)(action);
                button
                    .build()
                    .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
                    .finish()
            }
            None => button.disabled().build().finish(),
        }
    }
}

/// How the component is installed and where, e.g. "Native install · ~/.local/share/claude".
fn detail_text(state: &ComponentState) -> Option<String> {
    let location = state.location.as_deref()?;
    let (source, shown) = match state.source {
        // The installer keeps everything under `~/.local/share/claude`, two levels up.
        InstallSource::ClaudeNative => (
            "Native install",
            location.parent().and_then(Path::parent).unwrap_or(location),
        ),
        InstallSource::Npm => ("npm global", location),
        InstallSource::Homebrew => ("Homebrew", location),
        InstallSource::ChatGptBundle => ("ChatGPT app", location),
        InstallSource::Other => ("Installed", location),
    };
    Some(format!("{source} · {}", abbreviate_home(shown)))
}

fn abbreviate_home(path: &Path) -> String {
    match dirs::home_dir()
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(relative) => format!("~/{}", relative.display()),
        None => path.display().to_string(),
    }
}

fn reclaimable_bytes(candidates: &[CleanupCandidate]) -> u64 {
    candidates
        .iter()
        .map(|candidate| candidate.reclaimable_bytes)
        .sum()
}

fn older_versions(count: usize) -> String {
    if count == 1 {
        "1 older version".to_owned()
    } else {
        format!("{count} older versions")
    }
}

/// The candidates' versions, oldest first, with hard-linked ones marked "shared".
fn version_list(candidates: &[CleanupCandidate]) -> String {
    candidates
        .iter()
        .map(|candidate| {
            if candidate.shared {
                format!("{} (shared)", candidate.name)
            } else {
                candidate.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}
