//! Visual settings controls: card pickers that illustrate each option and live samples that preview
//! the current value. Only used when `FeatureFlag::LocalOnlyNoAccount` is enabled.
//!
//! Every illustration is drawn with WarpUI primitives in the current theme's colors, in the same
//! spirit as the theme thumbnails in [`crate::themes::theme::render_preview`].

use pathfinder_color::ColorU;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::icons::Icon;
use warp_core::ui::theme::color::internal_colors;
use warp_core::ui::theme::{Fill, WarpTheme};
use warp_features::FeatureFlag;
use warpui::Action;
use warpui::elements::{
    Align, Border, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Element, Empty,
    Expanded, Flex, Highlight, Hoverable, MainAxisSize, MouseStateHandle, ParentElement, Radius,
    Stack, Text, Wrap,
};
use warpui::fonts::{FamilyId, Properties, Weight};
use warpui::platform::Cursor;
use warpui::text_layout::TextStyle;
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};

use super::settings_page::HEADER_PADDING;
use crate::settings::{CursorDisplayType, DefaultSessionMode, InputBoxType, LocalAgentBackend};
use crate::terminal::block_list_viewport::InputMode;
use crate::terminal::cli_agent::CLIAgent;
use crate::terminal::safe_mode_settings::SecretDisplayMode;
use crate::workspace::tab_settings::{TabCloseButtonPosition, WorkspaceDecorationVisibility};

pub const ILLUSTRATION_WIDTH: f32 = 120.;
pub const ILLUSTRATION_HEIGHT: f32 = 72.;
const CARD_PADDING: f32 = 8.;
const CARD_SPACING: f32 = 8.;
const CARD_CORNER_RADIUS: f32 = 8.;
const SELECTED_BORDER_WIDTH: f32 = 2.;
const UNSELECTED_BORDER_WIDTH: f32 = 1.;
const CARD_LABEL_FONT_SIZE: f32 = 12.;
const WINDOW_CORNER_RADIUS: f32 = 4.;
const LINE_HEIGHT: f32 = 3.;
const LINE_GAP: f32 = 3.;
const SAMPLE_PADDING: f32 = 12.;
const SAMPLE_MIN_FONT_SIZE: f32 = 6.;
const SAMPLE_MAX_FONT_SIZE: f32 = 32.;
const CHECKER_SQUARE: f32 = 8.;
const MAX_BLUR_SOFTENING: f32 = 0.7;
const SAMPLE_SECRET_NAME: &str = "API_KEY=";
const SAMPLE_SECRET_VALUE: &str = "sk-123456";

/// Card order for the "Input position" picker, matching the dropdown it replaces.
pub const INPUT_MODE_OPTIONS: [InputMode; 3] = [
    InputMode::PinnedToBottom,
    InputMode::Waterfall,
    InputMode::PinnedToTop,
];

pub const CURSOR_TYPE_OPTIONS: [CursorDisplayType; 3] = [
    CursorDisplayType::Bar,
    CursorDisplayType::Block,
    CursorDisplayType::Underline,
];

pub const INPUT_TYPE_OPTIONS: [InputBoxType; 2] = [InputBoxType::Universal, InputBoxType::Classic];

pub const TAB_BAR_VISIBILITY_OPTIONS: [WorkspaceDecorationVisibility; 3] = [
    WorkspaceDecorationVisibility::AlwaysShow,
    WorkspaceDecorationVisibility::HideFullscreen,
    WorkspaceDecorationVisibility::OnHover,
];

pub const TAB_CLOSE_BUTTON_OPTIONS: [TabCloseButtonPosition; 2] =
    [TabCloseButtonPosition::Right, TabCloseButtonPosition::Left];

/// Most session modes offered as cards: terminal, agent, cloud agent and Docker sandbox.
pub const MAX_SESSION_MODE_CARDS: usize = 4;

pub fn input_mode_card_label(mode: InputMode) -> &'static str {
    match mode {
        InputMode::PinnedToBottom => "Pin to bottom",
        InputMode::Waterfall => "Start at top",
        InputMode::PinnedToTop => "Pin to top",
    }
}

pub fn cursor_type_card_label(cursor: CursorDisplayType) -> &'static str {
    match cursor {
        CursorDisplayType::Bar => "Bar",
        CursorDisplayType::Block => "Block",
        CursorDisplayType::Underline => "Underline",
    }
}

pub fn input_type_card_label(input_type: InputBoxType) -> &'static str {
    match input_type {
        InputBoxType::Universal => "Warp",
        InputBoxType::Classic => "Shell (PS1)",
    }
}

pub fn tab_bar_visibility_card_label(visibility: WorkspaceDecorationVisibility) -> &'static str {
    match visibility {
        WorkspaceDecorationVisibility::AlwaysShow => "Always",
        WorkspaceDecorationVisibility::HideFullscreen => "When windowed",
        WorkspaceDecorationVisibility::OnHover => "Only on hover",
    }
}

pub fn tab_close_button_card_label(position: TabCloseButtonPosition) -> &'static str {
    match position {
        TabCloseButtonPosition::Right => "Right",
        TabCloseButtonPosition::Left => "Left",
    }
}

/// The CLI agent whose branding represents `backend`.
pub fn backend_cli_agent(backend: LocalAgentBackend) -> CLIAgent {
    match backend {
        LocalAgentBackend::Claude => CLIAgent::Claude,
        LocalAgentBackend::Codex => CLIAgent::Codex,
    }
}

/// The built-in session modes offered as cards, in dropdown order. Tab configs are listed
/// individually by the dropdown, so they are never cards.
pub fn session_mode_card_options(
    cloud_agent_available: bool,
    docker_sandbox_available: bool,
) -> Vec<DefaultSessionMode> {
    [
        DefaultSessionMode::Terminal,
        DefaultSessionMode::Agent,
        DefaultSessionMode::CloudAgent,
        DefaultSessionMode::TabConfig,
        DefaultSessionMode::DockerSandbox,
    ]
    .into_iter()
    .filter(|mode| match mode {
        DefaultSessionMode::Terminal | DefaultSessionMode::Agent => true,
        DefaultSessionMode::CloudAgent => cloud_agent_available,
        DefaultSessionMode::TabConfig => false,
        DefaultSessionMode::DockerSandbox => docker_sandbox_available,
    })
    .collect()
}

/// Whether settings pages show card pickers and live samples instead of plain controls.
pub fn visual_settings_enabled() -> bool {
    FeatureFlag::LocalOnlyNoAccount.is_enabled()
}

/// Returns the position of `current` in `options`, if present.
pub fn selected_index<T: PartialEq>(options: &[T], current: &T) -> Option<usize> {
    options.iter().position(|option| option == current)
}

/// Clicking the card that is already selected must not dispatch: several settings are backed by
/// toggle actions, which would flip the value back.
pub fn click_changes_selection(selected: Option<usize>, clicked: usize) -> bool {
    selected != Some(clicked)
}

/// Linearly interpolates from `from` (t = 0) to `to` (t = 1), channel by channel.
pub fn mix(from: ColorU, to: ColorU, t: f32) -> ColorU {
    let t = t.clamp(0., 1.);
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    ColorU::new(
        channel(from.r, to.r),
        channel(from.g, to.g),
        channel(from.b, to.b),
        channel(from.a, to.a),
    )
}

/// Converts a window opacity percentage (clamped to 0-100) into an alpha channel value.
pub fn opacity_to_alpha(opacity_percent: u8) -> u8 {
    ((opacity_percent.min(100) as f32 / 100.) * 255.).round() as u8
}

/// How far the checkerboard behind the opacity swatch is washed out to suggest `blur_radius`,
/// from 0 (no blur) to [`MAX_BLUR_SOFTENING`] at `max_radius`.
pub fn blur_softening(blur_radius: u8, max_radius: u8) -> f32 {
    if max_radius == 0 {
        return 0.;
    }
    (blur_radius.min(max_radius) as f32 / max_radius as f32) * MAX_BLUR_SOFTENING
}

/// Keeps live samples legible without letting very large font sizes blow up the settings page.
pub fn sample_font_size(font_size: f32) -> f32 {
    font_size.clamp(SAMPLE_MIN_FONT_SIZE, SAMPLE_MAX_FONT_SIZE)
}

/// Gutter labels for `line_count` lines with the cursor on 1-based `cursor_line`. Relative mode
/// shows the distance to the cursor line except on the cursor line itself, like Vim's
/// `number relativenumber`.
pub fn gutter_numbers(relative: bool, cursor_line: usize, line_count: usize) -> Vec<usize> {
    (1..=line_count)
        .map(|line| {
            if relative && line != cursor_line {
                line.abs_diff(cursor_line)
            } else {
                line
            }
        })
        .collect()
}

/// The secret part of the redaction sample as it appears in the block list for `mode`.
pub fn redacted_secret(mode: SecretDisplayMode, secret: &str) -> String {
    match mode {
        SecretDisplayMode::Asterisks => "*".repeat(secret.chars().count()),
        SecretDisplayMode::Strikethrough | SecretDisplayMode::AlwaysShow => secret.to_string(),
    }
}

/// One selectable card: an illustration, a label, and the action the existing control dispatches
/// for this option.
pub struct CardOption<A> {
    pub label: &'static str,
    pub illustration: Box<dyn Element>,
    pub action: A,
}

impl<A> CardOption<A> {
    pub fn new(label: &'static str, illustration: Box<dyn Element>, action: A) -> Self {
        Self {
            label,
            illustration,
            action,
        }
    }
}

/// A row of up to `N` selectable illustrated cards. The mouse states are created once with the
/// owning widget.
pub struct CardPicker<const N: usize> {
    mouse_states: [MouseStateHandle; N],
}

impl<const N: usize> Default for CardPicker<N> {
    fn default() -> Self {
        Self {
            mouse_states: std::array::from_fn(|_| MouseStateHandle::default()),
        }
    }
}

impl<const N: usize> CardPicker<N> {
    /// Renders the cards in a wrapping row. Options beyond `N` are not rendered.
    pub fn render<A: Action + Clone>(
        &self,
        options: Vec<CardOption<A>>,
        selected: Option<usize>,
        enabled: bool,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        debug_assert!(
            options.len() <= N,
            "CardPicker has fewer mouse states than options"
        );
        let mut row = Wrap::row()
            .with_spacing(CARD_SPACING)
            .with_run_spacing(CARD_SPACING);
        for (index, (option, mouse_state)) in
            options.into_iter().zip(&self.mouse_states).enumerate()
        {
            row.add_child(render_card(
                option,
                mouse_state.clone(),
                selected == Some(index),
                enabled,
                click_changes_selection(selected, index),
                appearance,
            ));
        }
        row.finish()
    }
}

fn render_card<A: Action + Clone>(
    option: CardOption<A>,
    mouse_state: MouseStateHandle,
    is_selected: bool,
    enabled: bool,
    dispatch_on_click: bool,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let CardOption {
        label,
        illustration,
        action,
    } = option;
    let label_color = if enabled {
        theme.active_ui_text_color()
    } else {
        theme.disabled_ui_text_color()
    };
    let ui_font_family = appearance.ui_font_family();

    let hoverable = Hoverable::new(mouse_state, |state| {
        let border_width = if is_selected {
            SELECTED_BORDER_WIDTH
        } else {
            UNSELECTED_BORDER_WIDTH
        };
        let border_color = if is_selected {
            theme.accent()
        } else {
            theme.outline()
        };
        let mut illustration = Container::new(
            ConstrainedBox::new(illustration)
                .with_width(ILLUSTRATION_WIDTH)
                .with_height(ILLUSTRATION_HEIGHT)
                .finish(),
        );
        if !enabled {
            illustration = illustration.with_foreground_overlay(theme.surface_1().with_opacity(60));
        }
        let content = Flex::column()
            .with_child(illustration.finish())
            .with_child(
                Container::new(
                    Text::new_inline(label, ui_font_family, CARD_LABEL_FONT_SIZE)
                        .with_color(label_color.into_solid())
                        .finish(),
                )
                .with_margin_top(6.)
                .finish(),
            )
            .finish();
        let mut card = Container::new(content)
            .with_uniform_padding(CARD_PADDING - border_width)
            .with_border(Border::all(border_width).with_border_fill(border_color))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(CARD_CORNER_RADIUS)));
        if enabled && !is_selected && state.is_hovered() {
            card = card.with_background(internal_colors::fg_overlay_1(theme));
        }
        card.finish()
    });

    if !enabled {
        return hoverable.disable().finish();
    }
    let hoverable = hoverable.with_cursor(Cursor::PointingHand);
    if !dispatch_on_click {
        return hoverable.finish();
    }
    hoverable
        .on_click(move |ctx, _, _| ctx.dispatch_typed_action(action.clone()))
        .finish()
}

/// A settings row whose control is a card picker: `label` on top, an optional description, then
/// the cards.
pub fn render_card_picker_row(
    label: Box<dyn Element>,
    description: Option<&str>,
    cards: Box<dyn Element>,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let mut column = Flex::column().with_child(label);
    if let Some(description) = description {
        column.add_child(render_description(description, appearance));
    }
    column.add_child(Container::new(cards).with_margin_top(8.).finish());
    Container::new(column.finish())
        .with_padding_bottom(HEADER_PADDING)
        .finish()
}

fn render_description(description: &str, appearance: &Appearance) -> Box<dyn Element> {
    appearance
        .ui_builder()
        .paragraph(description.to_string())
        .with_style(UiComponentStyles {
            font_color: Some(internal_colors::text_sub(
                appearance.theme(),
                appearance.theme().surface_1(),
            )),
            font_size: Some(12.),
            margin: Some(Coords::default().top(4.)),
            ..Default::default()
        })
        .build()
        .finish()
}

/// A bordered, rounded frame that previews the current value of the settings around it.
pub fn render_live_sample(content: Box<dyn Element>, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    Container::new(
        Container::new(content)
            .with_uniform_padding(SAMPLE_PADDING)
            .with_background(theme.background())
            .with_border(Border::all(1.).with_border_fill(theme.outline()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(CARD_CORNER_RADIUS)))
            .finish(),
    )
    .with_margin_bottom(HEADER_PADDING)
    .finish()
}

struct Palette {
    background: ColorU,
    chrome: ColorU,
    pill: ColorU,
    line: ColorU,
    faint_line: ColorU,
    outline: ColorU,
    accent: ColorU,
    cursor: ColorU,
    text: ColorU,
    sub_text: ColorU,
}

impl Palette {
    fn new(theme: &WarpTheme) -> Self {
        Self {
            background: theme.background().into_solid(),
            chrome: theme.surface_2().into_solid(),
            pill: theme.surface_3().into_solid(),
            line: theme.foreground().with_opacity(45).into_solid(),
            faint_line: theme.foreground().with_opacity(20).into_solid(),
            outline: theme.outline().into_solid(),
            accent: theme.accent().into_solid(),
            cursor: theme.cursor().into_solid(),
            text: theme.foreground().into_solid(),
            sub_text: theme.sub_text_color(theme.background()).into_solid(),
        }
    }
}

fn fixed_height(element: Box<dyn Element>, height: f32) -> Box<dyn Element> {
    ConstrainedBox::new(element).with_height(height).finish()
}

fn sized(element: Box<dyn Element>, width: f32, height: f32) -> Box<dyn Element> {
    ConstrainedBox::new(element)
        .with_width(width)
        .with_height(height)
        .finish()
}

fn rounded_rect(color: ColorU, width: f32, height: f32, radius: f32) -> Box<dyn Element> {
    sized(
        Container::new(Empty::new().finish())
            .with_background_color(color)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(radius)))
            .finish(),
        width,
        height,
    )
}

fn content_line(color: ColorU, width: f32) -> Box<dyn Element> {
    Container::new(rounded_rect(color, width, LINE_HEIGHT, LINE_HEIGHT / 2.))
        .with_margin_bottom(LINE_GAP)
        .finish()
}

fn content_lines(color: ColorU, widths: &[f32]) -> Box<dyn Element> {
    let mut column = Flex::column();
    for width in widths {
        column.add_child(content_line(color, *width));
    }
    column.finish()
}

/// A column that fills its frame, stretching children across it.
fn frame_column() -> Flex {
    Flex::column()
        .with_main_axis_size(MainAxisSize::Max)
        .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
}

/// A column that fills its frame vertically so a [`spacer`] can push content apart.
fn body_column() -> Flex {
    Flex::column().with_main_axis_size(MainAxisSize::Max)
}

fn spacer() -> Box<dyn Element> {
    Expanded::new(1., Empty::new().finish()).finish()
}

fn tab_pill(color: ColorU) -> Box<dyn Element> {
    Container::new(rounded_rect(color, 22., 6., 3.))
        .with_margin_right(3.)
        .finish()
}

fn input_bar(palette: &Palette, width: f32) -> Box<dyn Element> {
    sized(
        Container::new(
            Align::new(rounded_rect(palette.cursor, 1., 5., 0.))
                .left()
                .finish(),
        )
        .with_padding_left(4.)
        .with_border(Border::all(1.).with_border_color(palette.outline))
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(2.)))
        .finish(),
        width,
        10.,
    )
}

/// A title bar strip, optionally holding tab pills, the first of which is active.
fn title_bar(palette: &Palette, tab_count: usize, tab_opacity: f32) -> Box<dyn Element> {
    let mut row = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
    for index in 0..tab_count {
        let color = if index == 0 {
            palette.background
        } else {
            palette.pill
        };
        row.add_child(tab_pill(mix(palette.chrome, color, tab_opacity)));
    }
    fixed_height(
        Container::new(row.finish())
            .with_padding_left(4.)
            .with_padding_top(3.)
            .with_background_color(palette.chrome)
            .finish(),
        12.,
    )
}

/// The shared mini "window": a rounded frame in the terminal background color holding `content`.
fn window_frame(palette: &Palette, content: Box<dyn Element>) -> Box<dyn Element> {
    Container::new(content)
        .with_background_color(palette.background)
        .with_border(Border::all(1.).with_border_color(palette.outline))
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(WINDOW_CORNER_RADIUS)))
        .finish()
}

fn padded_body(content: Box<dyn Element>) -> Box<dyn Element> {
    Expanded::new(
        1.,
        Container::new(content).with_uniform_padding(6.).finish(),
    )
    .finish()
}

/// A window with a horizontal tab strip, a few output lines and an input bar at the bottom.
fn terminal_window(palette: &Palette, tab_opacity: f32) -> Box<dyn Element> {
    window_frame(
        palette,
        frame_column()
            .with_child(title_bar(palette, 3, tab_opacity))
            .with_child(padded_body(
                body_column()
                    .with_child(content_lines(palette.line, &[60., 84., 44.]))
                    .with_child(spacer())
                    .with_child(input_bar(palette, 104.))
                    .finish(),
            ))
            .finish(),
    )
}

pub fn horizontal_tabs_illustration(theme: &WarpTheme) -> Box<dyn Element> {
    terminal_window(&Palette::new(theme), 1.)
}

pub fn vertical_tabs_illustration(theme: &WarpTheme) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    let mut tab_column = Flex::column();
    for (index, color) in [palette.accent, palette.pill, palette.pill]
        .into_iter()
        .enumerate()
    {
        let pill = rounded_rect(color, 20., 6., 3.);
        tab_column.add_child(
            Container::new(pill)
                .with_margin_bottom(if index == 2 { 0. } else { 4. })
                .finish(),
        );
    }
    let sidebar = Container::new(tab_column.finish())
        .with_uniform_padding(4.)
        .with_background_color(palette.chrome)
        .finish();
    window_frame(
        &palette,
        frame_column()
            .with_child(title_bar(&palette, 0, 1.))
            .with_child(
                Expanded::new(
                    1.,
                    Flex::row()
                        .with_main_axis_size(MainAxisSize::Max)
                        .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                        .with_child(sidebar)
                        .with_child(padded_body(
                            body_column()
                                .with_child(content_lines(palette.line, &[50., 70., 36.]))
                                .with_child(spacer())
                                .with_child(input_bar(&palette, 76.))
                                .finish(),
                        ))
                        .finish(),
                )
                .finish(),
            )
            .finish(),
    )
}

pub fn input_position_illustration(theme: &WarpTheme, mode: InputMode) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    let lines = || content_lines(palette.line, &[56., 80., 40.]);
    let input = || {
        Container::new(input_bar(&palette, 104.))
            .with_margin_bottom(LINE_GAP)
            .finish()
    };
    let body = match mode {
        InputMode::PinnedToBottom => body_column()
            .with_child(spacer())
            .with_child(lines())
            .with_child(input_bar(&palette, 104.)),
        InputMode::Waterfall => body_column()
            .with_child(lines())
            .with_child(input())
            .with_child(spacer()),
        InputMode::PinnedToTop => body_column()
            .with_child(input())
            .with_child(lines())
            .with_child(spacer()),
    };
    window_frame(
        &palette,
        frame_column()
            .with_child(title_bar(&palette, 0, 1.))
            .with_child(padded_body(body.finish()))
            .finish(),
    )
}

pub fn cursor_illustration(
    theme: &WarpTheme,
    monospace_font_family: FamilyId,
    cursor_type: CursorDisplayType,
) -> Box<dyn Element> {
    const FONT_SIZE: f32 = 12.;
    const CELL_WIDTH: f32 = FONT_SIZE * 0.6;
    const CELL_HEIGHT: f32 = 14.;
    let palette = Palette::new(theme);
    let cursor = match cursor_type {
        CursorDisplayType::Bar => rounded_rect(palette.cursor, 2., CELL_HEIGHT, 0.),
        CursorDisplayType::Block => rounded_rect(
            mix(palette.background, palette.cursor, 0.8),
            CELL_WIDTH,
            CELL_HEIGHT,
            0.,
        ),
        CursorDisplayType::Underline => sized(
            Align::new(rounded_rect(palette.cursor, CELL_WIDTH, 2., 0.))
                .bottom_left()
                .finish(),
            CELL_WIDTH,
            CELL_HEIGHT,
        ),
    };
    let line = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(
            Text::new_inline("ls -la ", monospace_font_family, FONT_SIZE)
                .with_color(palette.text)
                .finish(),
        )
        .with_child(cursor)
        .finish();
    window_frame(&palette, Align::new(line).finish())
}

pub fn warp_input_illustration(theme: &WarpTheme) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    let chips = Flex::row()
        .with_child(
            Container::new(rounded_rect(theme.ansi_fg_magenta(), 30., 5., 2.5))
                .with_margin_right(4.)
                .finish(),
        )
        .with_child(rounded_rect(theme.ansi_fg_green(), 22., 5., 2.5))
        .finish();
    let input_box = Container::new(
        frame_column()
            .with_child(Container::new(chips).with_margin_bottom(5.).finish())
            .with_child(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Container::new(rounded_rect(palette.line, 40., LINE_HEIGHT, 1.5))
                            .with_margin_right(2.)
                            .finish(),
                    )
                    .with_child(rounded_rect(palette.cursor, 1., 7., 0.))
                    .finish(),
            )
            .finish(),
    )
    .with_uniform_padding(6.)
    .with_border(Border::top(1.).with_border_color(palette.outline))
    .finish();
    window_frame(
        &palette,
        frame_column()
            .with_child(padded_body(content_lines(palette.line, &[70., 46.])))
            .with_child(input_box)
            .finish(),
    )
}

pub fn shell_prompt_illustration(
    theme: &WarpTheme,
    monospace_font_family: FamilyId,
) -> Box<dyn Element> {
    const FONT_SIZE: f32 = 9.;
    let palette = Palette::new(theme);
    let prompt = Flex::row()
        .with_cross_axis_alignment(CrossAxisAlignment::Center)
        .with_child(
            Text::new_inline("user@host", monospace_font_family, FONT_SIZE)
                .with_color(theme.ansi_fg_green())
                .finish(),
        )
        .with_child(
            Text::new_inline(" ~ % ", monospace_font_family, FONT_SIZE)
                .with_color(palette.text)
                .finish(),
        )
        .with_child(rounded_rect(palette.cursor, 5., 10., 0.))
        .finish();
    window_frame(
        &palette,
        frame_column()
            .with_child(padded_body(
                body_column()
                    .with_child(content_lines(palette.line, &[70., 46.]))
                    .with_child(spacer())
                    .with_child(prompt)
                    .finish(),
            ))
            .finish(),
    )
}

pub fn tab_bar_visibility_illustration(
    theme: &WarpTheme,
    visibility: WorkspaceDecorationVisibility,
) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    match visibility {
        WorkspaceDecorationVisibility::AlwaysShow => terminal_window(&palette, 1.),
        WorkspaceDecorationVisibility::OnHover => terminal_window(&palette, 0.3),
        WorkspaceDecorationVisibility::HideFullscreen => {
            let windowed = sized(
                window_frame(
                    &palette,
                    frame_column()
                        .with_child(title_bar(&palette, 2, 1.))
                        .with_child(padded_body(content_lines(palette.line, &[30., 40.])))
                        .finish(),
                ),
                56.,
                ILLUSTRATION_HEIGHT,
            );
            let fullscreen = sized(
                Container::new(
                    Container::new(content_lines(palette.line, &[30., 40.]))
                        .with_uniform_padding(6.)
                        .finish(),
                )
                .with_background_color(palette.background)
                .with_border(Border::all(1.).with_border_color(palette.outline))
                .finish(),
                56.,
                ILLUSTRATION_HEIGHT,
            );
            Flex::row()
                .with_child(Container::new(windowed).with_margin_right(8.).finish())
                .with_child(fullscreen)
                .finish()
        }
    }
}

pub fn tab_close_button_illustration(
    theme: &WarpTheme,
    ui_font_family: FamilyId,
    position: TabCloseButtonPosition,
) -> Box<dyn Element> {
    const FONT_SIZE: f32 = 11.;
    let palette = Palette::new(theme);
    let close = Text::new_inline("×", ui_font_family, FONT_SIZE)
        .with_color(palette.sub_text)
        .finish();
    let title = Text::new_inline("zsh", ui_font_family, FONT_SIZE)
        .with_color(palette.text)
        .finish();
    let mut row = Flex::row()
        .with_main_axis_size(MainAxisSize::Max)
        .with_cross_axis_alignment(CrossAxisAlignment::Center);
    match position {
        TabCloseButtonPosition::Left => {
            row.add_child(close);
            row.add_child(Container::new(title).with_margin_left(8.).finish());
            row.add_child(spacer());
        }
        TabCloseButtonPosition::Right => {
            row.add_child(title);
            row.add_child(spacer());
            row.add_child(close);
        }
    }
    let tab = sized(
        Container::new(row.finish())
            .with_horizontal_padding(8.)
            .with_background_color(palette.background)
            .with_border(Border::all(1.).with_border_color(palette.outline))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .finish(),
        84.,
        22.,
    );
    Container::new(Align::new(tab).finish())
        .with_background_color(palette.chrome)
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(WINDOW_CORNER_RADIUS)))
        .finish()
}

/// The agent's logo centered on a circle of its brand color.
pub fn agent_backend_illustration(
    theme: &WarpTheme,
    backend: LocalAgentBackend,
) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    window_frame(
        &palette,
        Align::new(agent_logo(theme, backend, 36.)).finish(),
    )
}

/// The agent's logo on a circle of its brand color, `diameter` wide.
pub fn agent_logo(
    theme: &WarpTheme,
    backend: LocalAgentBackend,
    diameter: f32,
) -> Box<dyn Element> {
    let agent = backend_cli_agent(backend);
    let brand_color = agent.brand_color().unwrap_or(theme.accent().into_solid());
    let icon_color = agent.brand_icon_color();
    let icon_size = diameter * 5. / 9.;
    let icon_element = match agent.icon() {
        Some(icon) => sized(
            icon.to_warpui_icon(Fill::Solid(icon_color)).finish(),
            icon_size,
            icon_size,
        ),
        None => Empty::new().finish(),
    };
    sized(
        Container::new(Align::new(icon_element).finish())
            .with_background_color(brand_color)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(diameter / 2.)))
            .finish(),
        diameter,
        diameter,
    )
}

pub fn session_mode_illustration(theme: &WarpTheme, mode: DefaultSessionMode) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    let body = match mode {
        DefaultSessionMode::Terminal | DefaultSessionMode::TabConfig => body_column()
            .with_child(content_lines(palette.line, &[56., 80., 40.]))
            .with_child(spacer())
            .with_child(input_bar(&palette, 104.))
            .finish(),
        DefaultSessionMode::Agent => body_column()
            .with_child(fixed_height(
                Align::new(rounded_rect(
                    mix(palette.background, palette.accent, 0.6),
                    52.,
                    9.,
                    4.5,
                ))
                .right()
                .finish(),
                13.,
            ))
            .with_child(content_lines(palette.line, &[84., 70., 50.]))
            .with_child(spacer())
            .with_child(input_bar(&palette, 104.))
            .finish(),
        DefaultSessionMode::CloudAgent | DefaultSessionMode::DockerSandbox => {
            let icon = if mode == DefaultSessionMode::CloudAgent {
                Icon::Cloud
            } else {
                Icon::Docker
            };
            body_column()
                .with_child(
                    Container::new(
                        Flex::row()
                            .with_cross_axis_alignment(CrossAxisAlignment::Center)
                            .with_child(
                                Container::new(sized(
                                    icon.to_warpui_icon(Fill::Solid(palette.accent)).finish(),
                                    12.,
                                    12.,
                                ))
                                .with_margin_right(6.)
                                .finish(),
                            )
                            .with_child(content_lines(palette.line, &[50.]))
                            .finish(),
                    )
                    .with_margin_bottom(4.)
                    .finish(),
                )
                .with_child(content_lines(palette.line, &[80., 40.]))
                .with_child(spacer())
                .with_child(input_bar(&palette, 104.))
                .finish()
        }
    };
    window_frame(
        &palette,
        frame_column()
            .with_child(title_bar(&palette, 0, 1.))
            .with_child(padded_body(body))
            .finish(),
    )
}

/// The terminal font settings the font sample reflects.
pub struct FontSample {
    pub family: FamilyId,
    pub size: f32,
    pub weight: Weight,
    pub line_height_ratio: f32,
    pub ligatures: bool,
    pub agent_family: FamilyId,
}

pub fn font_sample(theme: &WarpTheme, sample: FontSample) -> Box<dyn Element> {
    const TERMINAL_TEXT: &str = "git commit -m \"fix\" => != ->";
    const AGENT_TEXT: &str = "Agent: I fixed the failing test.";
    let palette = Palette::new(theme);
    let size = sample_font_size(sample.size);
    let properties = Properties::default().weight(sample.weight);
    let text = |content: &'static str| {
        Text::new_inline(content, sample.family, size)
            .with_style(properties)
            .with_line_height_ratio(sample.line_height_ratio)
            .with_color(palette.text)
            .finish()
    };
    // Shaping a run as a single text element lets the font substitute ligatures; laying each
    // character out on its own mimics the terminal grid with ligatures turned off.
    let terminal_line = if sample.ligatures {
        text(TERMINAL_TEXT)
    } else {
        let mut row = Flex::row();
        for (start, ch) in TERMINAL_TEXT.char_indices() {
            row.add_child(text(&TERMINAL_TEXT[start..start + ch.len_utf8()]));
        }
        row.finish()
    };
    Flex::column()
        .with_child(terminal_line)
        .with_child(
            Container::new(
                Text::new_inline(AGENT_TEXT, sample.agent_family, size)
                    .with_line_height_ratio(sample.line_height_ratio)
                    .with_color(palette.sub_text)
                    .finish(),
            )
            .with_margin_top(6.)
            .finish(),
        )
        .finish()
}

pub fn blocks_sample(
    theme: &WarpTheme,
    monospace_font_family: FamilyId,
    compact: bool,
    show_dividers: bool,
) -> Box<dyn Element> {
    const FONT_SIZE: f32 = 11.;
    let palette = Palette::new(theme);
    let vertical_padding = if compact { 3. } else { 9. };
    let block = |command: &'static str, output: &'static str, is_first: bool| {
        let mut container = Container::new(
            Flex::column()
                .with_child(
                    Text::new_inline(command, monospace_font_family, FONT_SIZE)
                        .with_color(palette.text)
                        .finish(),
                )
                .with_child(
                    Text::new_inline(output, monospace_font_family, FONT_SIZE)
                        .with_color(palette.sub_text)
                        .finish(),
                )
                .finish(),
        )
        .with_vertical_padding(vertical_padding);
        if show_dividers && !is_first {
            container = container.with_border(Border::top(1.).with_border_color(palette.outline));
        }
        container.finish()
    };
    Flex::column()
        .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
        .with_child(block("$ git status", "On branch main", true))
        .with_child(block("$ cargo test", "test result: ok. 42 passed", false))
        .finish()
}

pub fn dim_panes_sample(theme: &WarpTheme, dim_inactive: bool) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    let pane = |widths: &[f32]| {
        sized(
            Container::new(content_lines(palette.line, widths))
                .with_uniform_padding(8.)
                .with_background_color(palette.background)
                .finish(),
            ILLUSTRATION_WIDTH,
            ILLUSTRATION_HEIGHT - 16.,
        )
    };
    let mut inactive = Container::new(pane(&[70., 50., 90.]));
    if dim_inactive {
        inactive = inactive.with_foreground_overlay(theme.inactive_pane_overlay());
    }
    let active = Container::new(pane(&[80., 60., 40.]))
        .with_border(Border::all(1.).with_border_color(palette.accent))
        .finish();
    Flex::row()
        .with_child(active)
        .with_child(
            Container::new(inactive.finish())
                .with_border(Border::all(1.).with_border_color(palette.outline))
                .with_margin_left(4.)
                .finish(),
        )
        .finish()
}

pub fn opacity_sample(
    theme: &WarpTheme,
    ui_font_family: FamilyId,
    opacity_percent: u8,
    softening: f32,
) -> Box<dyn Element> {
    const WIDTH: f32 = 240.;
    const HEIGHT: f32 = 48.;
    let palette = Palette::new(theme);
    let light = mix(palette.background, palette.text, 0.55);
    let dark = mix(palette.background, palette.text, 0.15);
    let average = mix(light, dark, 0.5);
    let light = mix(light, average, softening);
    let dark = mix(dark, average, softening);

    let columns = (WIDTH / CHECKER_SQUARE) as usize;
    let rows = (HEIGHT / CHECKER_SQUARE) as usize;
    let mut checker = Flex::column();
    for row in 0..rows {
        let mut checker_row = Flex::row();
        for column in 0..columns {
            let color = if (row + column) % 2 == 0 { light } else { dark };
            checker_row.add_child(rounded_rect(color, CHECKER_SQUARE, CHECKER_SQUARE, 0.));
        }
        checker.add_child(checker_row.finish());
    }

    let mut window_color = palette.background;
    window_color.a = opacity_to_alpha(opacity_percent);
    let window = Container::new(
        Align::new(
            Text::new_inline(format!("{opacity_percent}%"), ui_font_family, 12.)
                .with_color(palette.text)
                .finish(),
        )
        .finish(),
    )
    .with_background_color(window_color)
    .finish();

    let mut stack = Stack::new();
    stack.add_child(checker.finish());
    stack.add_child(sized(window, WIDTH, HEIGHT));
    Container::new(sized(stack.finish(), WIDTH, HEIGHT))
        .with_border(Border::all(1.).with_border_color(palette.outline))
        .finish()
}

/// A tools panel tab shown in the tools panel diagram.
pub struct ToolsPanelEntry {
    pub icon: Icon,
    pub label: &'static str,
    pub enabled: bool,
}

pub fn tools_panel_sample(
    theme: &WarpTheme,
    ui_font_family: FamilyId,
    entries: &[ToolsPanelEntry],
) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    let disabled = theme.disabled_ui_text_color().into_solid();
    let mut sidebar = Flex::column();
    for entry in entries {
        let (icon_color, text_color, background) = if entry.enabled {
            (
                palette.accent,
                palette.text,
                mix(palette.chrome, palette.accent, 0.15),
            )
        } else {
            (disabled, disabled, palette.chrome)
        };
        sidebar.add_child(
            Container::new(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Container::new(sized(
                            entry.icon.to_warpui_icon(Fill::Solid(icon_color)).finish(),
                            12.,
                            12.,
                        ))
                        .with_margin_right(6.)
                        .finish(),
                    )
                    .with_child(
                        Text::new_inline(entry.label, ui_font_family, 11.)
                            .with_color(text_color)
                            .finish(),
                    )
                    .finish(),
            )
            .with_uniform_padding(4.)
            .with_margin_bottom(2.)
            .with_background_color(background)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
            .finish(),
        );
    }
    let content = Container::new(content_lines(palette.line, &[90., 120., 70., 100.]))
        .with_uniform_padding(8.)
        .finish();
    window_frame(
        &palette,
        Flex::row()
            .with_child(
                Container::new(sidebar.finish())
                    .with_uniform_padding(4.)
                    .with_background_color(palette.chrome)
                    .finish(),
            )
            .with_child(content)
            .finish(),
    )
}

pub fn secret_redaction_sample(
    theme: &WarpTheme,
    monospace_font_family: FamilyId,
    font_size: f32,
    mode: SecretDisplayMode,
) -> Box<dyn Element> {
    let palette = Palette::new(theme);
    let secret = redacted_secret(mode, SAMPLE_SECRET_VALUE);
    let secret_start = SAMPLE_SECRET_NAME.chars().count();
    let secret_len = secret.chars().count();
    let mut text = Text::new_inline(
        format!("{SAMPLE_SECRET_NAME}{secret}"),
        monospace_font_family,
        sample_font_size(font_size),
    )
    .with_color(palette.text);
    match mode {
        SecretDisplayMode::Strikethrough => {
            text = text.with_single_highlight(
                Highlight::new().with_text_style(
                    TextStyle::new()
                        .with_foreground_color(palette.sub_text)
                        .with_show_strikethrough(true),
                ),
                (secret_start..secret_start + secret_len).collect(),
            );
        }
        SecretDisplayMode::Asterisks | SecretDisplayMode::AlwaysShow => {}
    }
    text.finish()
}

pub fn line_numbers_sample(
    theme: &WarpTheme,
    monospace_font_family: FamilyId,
    relative: bool,
) -> Box<dyn Element> {
    const FONT_SIZE: f32 = 11.;
    const CURSOR_LINE: usize = 3;
    const LINE_WIDTHS: [f32; 5] = [90., 130., 110., 70., 120.];
    let palette = Palette::new(theme);
    let numbers = gutter_numbers(relative, CURSOR_LINE, LINE_WIDTHS.len());
    let mut column = Flex::column();
    for (index, (number, width)) in numbers.into_iter().zip(LINE_WIDTHS).enumerate() {
        let is_cursor_line = index + 1 == CURSOR_LINE;
        let number_color = if is_cursor_line {
            palette.text
        } else {
            palette.sub_text
        };
        column.add_child(fixed_height(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Container::new(
                        ConstrainedBox::new(
                            Align::new(
                                Text::new_inline(
                                    number.to_string(),
                                    monospace_font_family,
                                    FONT_SIZE,
                                )
                                .with_color(number_color)
                                .finish(),
                            )
                            .right()
                            .finish(),
                        )
                        .with_width(18.)
                        .finish(),
                    )
                    .with_margin_right(10.)
                    .finish(),
                )
                .with_child(rounded_rect(
                    if is_cursor_line {
                        palette.line
                    } else {
                        palette.faint_line
                    },
                    width,
                    LINE_HEIGHT,
                    LINE_HEIGHT / 2.,
                ))
                .finish(),
            16.,
        ));
    }
    column.finish()
}

#[cfg(test)]
#[path = "visual_options_tests.rs"]
mod tests;
