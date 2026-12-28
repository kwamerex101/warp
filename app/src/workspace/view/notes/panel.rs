//! The notes content of the right panel: a header with an edit/preview switch, a search row,
//! then the scratchpad itself.

use std::io;
use std::time::Duration;

use blocking::unblock;
use panels_mcp::notes::{FileStamp, NotesFile, NotesStore};
use pathfinder_color::ColorU;
use string_offset::ByteOffset;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::icons::Icon;
use warp_core::ui::theme::color::internal_colors;
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::elements::new_scrollable::{NewScrollable, SingleAxisConfig};
use warpui::elements::{
    ChildView, ClippedScrollStateHandle, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, DEFAULT_UI_LINE_HEIGHT_RATIO, Fill, Flex, FormattedTextElement,
    MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement, Radius, Shrinkable, Text,
};
use warpui::fonts::{Properties, Weight};
use warpui::platform::Cursor;
use warpui::ui_components::button::Button;
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use warpui::{
    AppContext, Element, Entity, SingletonEntity, TypedActionView, View, ViewContext, ViewHandle,
};

use super::merge::merge_external_append;
use super::search::find_matches;
use crate::editor::{
    EditOrigin, EditorOptions, EditorView, EnterAction, EnterSettings, Event as EditorEvent,
    InteractionState, SingleLineEditorOptions, TextOptions,
};
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::ui_components::buttons::icon_button_with_color;
use crate::workspace::WorkspaceAction;

/// How long after the last edit the note is written to disk.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
/// How often a visible panel looks for changes agents made to the file.
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const BODY_FONT_SIZE: f32 = 13.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Edit,
    Preview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Next,
    Previous,
}

#[derive(Clone, Debug)]
pub enum NotesPanelAction {
    SetMode(Mode),
    SendToChat,
    Step(Step),
}

pub enum NotesPanelEvent {
    /// Text to put at the cursor of the active tab's chat.
    InsertText(String),
}

struct Saved {
    stamp: FileStamp,
    /// What was written.
    text: String,
    /// The file's text before the write, if something had been appended to it elsewhere.
    appended_to: Option<String>,
}

/// Writes `ours`, keeping anything appended to the file since it held `base`.
fn save_merged(store: &NotesStore, base: &str, ours: String) -> io::Result<Saved> {
    let appended_to = match store.load() {
        Ok(file) => {
            Some(file.text).filter(|theirs| theirs.len() > base.len() && theirs.starts_with(base))
        }
        // Writing may still work, and is the only way to keep the user's edits.
        Err(err) => {
            log::warn!("Couldn't check the notes file before saving: {err}");
            None
        }
    };
    let text = match &appended_to {
        Some(theirs) => merge_external_append(base, &ours, theirs),
        None => ours,
    };
    let stamp = store.save(&text)?;
    Ok(Saved {
        stamp,
        text,
        appended_to,
    })
}

#[derive(Default)]
struct MouseStates {
    close: MouseStateHandle,
    edit_tab: MouseStateHandle,
    preview_tab: MouseStateHandle,
    send: MouseStateHandle,
    previous_match: MouseStateHandle,
    next_match: MouseStateHandle,
}

pub struct NotesPanelView {
    /// `None` when there is no home directory to keep the note in.
    store: Option<NotesStore>,
    editor: ViewHandle<EditorView>,
    search_editor: ViewHandle<EditorView>,
    mode: Mode,
    is_visible: bool,
    /// The editor takes input only once the file has been read, so a save can never replace
    /// notes that were never shown.
    has_loaded: bool,
    load_in_flight: bool,
    /// The file as this panel last read or wrote it.
    loaded_stamp: Option<FileStamp>,
    /// The file's text as this panel last read or wrote it.
    base_text: String,
    poll_timer: Option<SpawnedFutureHandle>,
    /// Edits the file does not have yet.
    dirty: bool,
    save_in_flight: bool,
    resave_pending: bool,
    save_timer: Option<SpawnedFutureHandle>,
    /// A load or save failure shown under the note.
    status: Option<String>,
    matches: Vec<std::ops::Range<usize>>,
    /// The match last jumped to, as an index into `matches`.
    current_match: Option<usize>,
    preview_scroll: ClippedScrollStateHandle,
    mouse_states: MouseStates,
}

fn notes_editor(ctx: &mut ViewContext<NotesPanelView>) -> ViewHandle<EditorView> {
    ctx.add_view(|ctx| {
        let font_size = Appearance::as_ref(ctx).ui_font_size();
        let mut editor = EditorView::new(
            EditorOptions {
                text: TextOptions {
                    font_size_override: Some(font_size),
                    ..Default::default()
                },
                soft_wrap: true,
                placeholder_soft_wrap: true,
                enter_settings: EnterSettings {
                    enter: EnterAction::InsertNewLineIfMultiLine,
                    ..Default::default()
                },
                ..Default::default()
            },
            ctx,
        );
        editor.set_placeholder_text("Jot something down\u{2026}", ctx);
        editor.set_interaction_state(InteractionState::Disabled, ctx);
        editor
    })
}

fn search_editor(ctx: &mut ViewContext<NotesPanelView>) -> ViewHandle<EditorView> {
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
        editor.set_placeholder_text("Search notes", ctx);
        editor
    })
}

impl NotesPanelView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let editor = notes_editor(ctx);
        ctx.subscribe_to_view(&editor, |me, _, event, ctx| {
            if let EditorEvent::Edited(origin) = event {
                me.on_notes_edited(*origin, ctx);
            }
        });

        let search_editor = search_editor(ctx);
        ctx.subscribe_to_view(&search_editor, |me, _, event, ctx| match event {
            EditorEvent::Edited(_) => me.refresh_matches(true, ctx),
            EditorEvent::Enter => me.step_match(Step::Next, ctx),
            EditorEvent::ShiftEnter => me.step_match(Step::Previous, ctx),
            EditorEvent::Escape => me
                .search_editor
                .update(ctx, |editor, ctx| editor.clear_buffer(ctx)),
            _ => {}
        });

        let store = NotesStore::default_path().map(NotesStore::new);
        let status = store
            .is_none()
            .then(|| "Couldn't find your home directory, so notes can't be saved.".to_string());
        Self {
            store,
            editor,
            search_editor,
            mode: Mode::Edit,
            is_visible: false,
            has_loaded: false,
            load_in_flight: false,
            loaded_stamp: None,
            base_text: String::new(),
            poll_timer: None,
            dirty: false,
            save_in_flight: false,
            resave_pending: false,
            save_timer: None,
            status,
            matches: Vec::new(),
            current_match: None,
            preview_scroll: Default::default(),
            mouse_states: MouseStates::default(),
        }
    }

    /// Picks up changes made to the file elsewhere while the panel is open, and writes pending
    /// edits when it closes.
    pub fn set_visible(&mut self, is_visible: bool, ctx: &mut ViewContext<Self>) {
        if self.is_visible == is_visible {
            return;
        }
        self.is_visible = is_visible;
        if is_visible {
            self.reload_if_changed(ctx);
            self.schedule_poll(ctx);
        } else {
            self.stop_polling();
            self.save_now(ctx);
        }
    }

    fn schedule_poll(&mut self, ctx: &mut ViewContext<Self>) {
        self.stop_polling();
        self.poll_timer = Some(ctx.spawn(Timer::after(POLL_INTERVAL), |me, _, ctx| {
            me.poll_timer = None;
            if me.is_visible {
                me.reload_if_changed(ctx);
                me.schedule_poll(ctx);
            }
        }));
    }

    fn stop_polling(&mut self) {
        if let Some(timer) = self.poll_timer.take() {
            timer.abort();
        }
    }

    fn reload_if_changed(&mut self, ctx: &mut ViewContext<Self>) {
        if self.dirty || self.save_in_flight || self.load_in_flight {
            return;
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        self.load_in_flight = true;
        let known = self.loaded_stamp.clone();
        let requested = known.clone();
        ctx.spawn(
            unblock(move || store.load_if_changed(requested.as_ref())),
            move |me, result, ctx| me.on_loaded(known, result, ctx),
        );
    }

    /// `known` is the stamp the read was started with.
    fn on_loaded(
        &mut self,
        known: Option<FileStamp>,
        result: io::Result<Option<NotesFile>>,
        ctx: &mut ViewContext<Self>,
    ) {
        self.load_in_flight = false;
        let changed = match result {
            Ok(None) => false,
            Ok(Some(file)) => {
                let cleared_status = self.status.take().is_some();
                // Edits made while the read was running win, and a save that finished meanwhile
                // makes the read stale.
                if self.dirty || self.save_in_flight || self.loaded_stamp != known {
                    cleared_status
                } else {
                    self.loaded_stamp = Some(file.stamp);
                    let text_changed = self.show_text(&file.text, ctx);
                    self.base_text = file.text;
                    let first_load = !self.has_loaded;
                    if first_load {
                        self.has_loaded = true;
                        self.editor.update(ctx, |editor, ctx| {
                            editor.set_interaction_state(InteractionState::Editable, ctx);
                        });
                    }
                    cleared_status || text_changed || first_load
                }
            }
            Err(err) => {
                let status = format!("Couldn't load notes: {err}");
                let is_new = self.status.as_ref() != Some(&status);
                if is_new {
                    log::warn!("{status}");
                    self.status = Some(status);
                }
                is_new
            }
        };
        if changed {
            ctx.notify();
        }
    }

    /// Replaces the editor text without counting it as a user edit, keeping the selection when
    /// text was only added at the end. Returns whether the text changed.
    fn show_text(&mut self, text: &str, ctx: &mut ViewContext<Self>) -> bool {
        let changed = self.editor.update(ctx, |editor, ctx| {
            let current = editor.buffer_text(ctx);
            if current == text {
                return false;
            }
            let selection = (!current.is_empty() && text.starts_with(&current)).then(|| {
                editor.start_byte_index_of_last_selection(ctx)
                    ..editor.end_byte_index_of_last_selection(ctx)
            });
            editor.system_reset_buffer_text(text, ctx);
            if let Some(selection) = selection {
                editor.select_ranges_by_byte_offset([selection], ctx);
            }
            true
        });
        if changed {
            self.refresh_matches(false, ctx);
        }
        changed
    }

    fn on_notes_edited(&mut self, origin: EditOrigin, ctx: &mut ViewContext<Self>) {
        if origin != EditOrigin::SystemEdit {
            self.dirty = true;
            self.schedule_save(ctx);
        }
        self.refresh_matches(false, ctx);
    }

    fn schedule_save(&mut self, ctx: &mut ViewContext<Self>) {
        if let Some(timer) = self.save_timer.take() {
            timer.abort();
        }
        self.save_timer = Some(ctx.spawn(Timer::after(SAVE_DEBOUNCE), |me, _, ctx| {
            me.save_timer = None;
            me.save_now(ctx);
        }));
    }

    fn save_now(&mut self, ctx: &mut ViewContext<Self>) {
        if let Some(timer) = self.save_timer.take() {
            timer.abort();
        }
        if !self.dirty {
            return;
        }
        if self.save_in_flight {
            self.resave_pending = true;
            return;
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        let text = self.editor.as_ref(ctx).buffer_text(ctx);
        let base = self.base_text.clone();
        self.dirty = false;
        self.save_in_flight = true;
        ctx.spawn(
            unblock(move || save_merged(&store, &base, text)),
            |me, result, ctx| me.on_saved(result, ctx),
        );
    }

    fn on_saved(&mut self, result: io::Result<Saved>, ctx: &mut ViewContext<Self>) {
        self.save_in_flight = false;
        match result {
            Ok(saved) => {
                // Without this the next save would drop what was appended elsewhere. The editor
                // may have moved on during the write, so only the addition is applied to it.
                if let Some(theirs) = &saved.appended_to {
                    let current = self.editor.as_ref(ctx).buffer_text(ctx);
                    let merged = merge_external_append(&self.base_text, &current, theirs);
                    self.show_text(&merged, ctx);
                }
                self.base_text = saved.text;
                self.loaded_stamp = Some(saved.stamp);
                self.status = None;
            }
            Err(err) => {
                log::warn!("Couldn't save notes: {err}");
                self.status = Some(format!("Couldn't save notes: {err}"));
                self.dirty = true;
                self.resave_pending = false;
            }
        }
        if self.resave_pending {
            self.resave_pending = false;
            self.save_now(ctx);
        }
        ctx.notify();
    }

    /// Recomputes the matches for the current query and note text. A new query forgets the match
    /// last jumped to; new note text only keeps it in range.
    fn refresh_matches(&mut self, query_changed: bool, ctx: &mut ViewContext<Self>) {
        let query = self.search_editor.as_ref(ctx).buffer_text(ctx);
        let text = self.editor.as_ref(ctx).buffer_text(ctx);
        self.matches = find_matches(&text, &query);
        self.current_match = match self.current_match {
            Some(index) if !query_changed && !self.matches.is_empty() => {
                Some(index.min(self.matches.len() - 1))
            }
            _ => None,
        };
        ctx.notify();
    }

    /// Selects the next or previous match in the note, wrapping around, and scrolls to it.
    fn step_match(&mut self, step: Step, ctx: &mut ViewContext<Self>) {
        self.refresh_matches(false, ctx);
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        let target = match (step, self.current_match) {
            (Step::Next, Some(index)) => (index + 1) % count,
            (Step::Previous, Some(index)) => (index + count - 1) % count,
            (Step::Next, None) => {
                let cursor = self.cursor_offset(ctx);
                self.matches
                    .iter()
                    .position(|range| range.start >= cursor)
                    .unwrap_or(0)
            }
            (Step::Previous, None) => {
                let cursor = self.cursor_offset(ctx);
                self.matches
                    .iter()
                    .rposition(|range| range.start < cursor)
                    .unwrap_or(count - 1)
            }
        };
        self.current_match = Some(target);
        self.mode = Mode::Edit;
        let range = self.matches[target].clone();
        self.editor.update(ctx, |editor, ctx| {
            editor.select_ranges_by_byte_offset(
                [ByteOffset::from(range.start)..ByteOffset::from(range.end)],
                ctx,
            );
        });
        ctx.notify();
    }

    fn cursor_offset(&self, ctx: &AppContext) -> usize {
        self.editor
            .as_ref(ctx)
            .start_byte_index_of_first_selection(ctx)
            .as_usize()
    }

    fn send_to_chat(&mut self, ctx: &mut ViewContext<Self>) {
        let editor = self.editor.as_ref(ctx);
        let selected = if self.mode == Mode::Edit {
            editor.selected_text(ctx)
        } else {
            String::new()
        };
        let text = if selected.is_empty() {
            editor.buffer_text(ctx)
        } else {
            selected
        };
        if !text.trim().is_empty() {
            ctx.emit(NotesPanelEvent::InsertText(text));
        }
    }

    fn match_label(&self, app: &AppContext) -> Option<String> {
        if self
            .search_editor
            .as_ref(app)
            .buffer_text(app)
            .trim()
            .is_empty()
        {
            return None;
        }
        Some(match (self.matches.len(), self.current_match) {
            (0, _) => "No matches".to_string(),
            (count, Some(index)) => format!("{} of {count}", index + 1),
            (1, None) => "1 match".to_string(),
            (count, None) => format!("{count} matches"),
        })
    }

    fn header_icon_button(
        &self,
        icon: Icon,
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

    /// One side of the edit/preview switch.
    fn render_mode_tab(
        &self,
        label: &'static str,
        mode: Mode,
        mouse_state: &MouseStateHandle,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let is_active = self.mode == mode;
        let (background, hover_background, content_color) = if is_active {
            (
                Fill::from(internal_colors::fg_overlay_3(theme)),
                Fill::from(internal_colors::fg_overlay_3(theme)),
                theme.main_text_color(theme.background()),
            )
        } else {
            (
                Fill::None,
                Fill::from(internal_colors::fg_overlay_2(theme)),
                theme.sub_text_color(theme.background()),
            )
        };
        let content = Text::new_inline(label.to_string(), appearance.ui_font_family(), 12.)
            .with_style(Properties::default().weight(Weight::Semibold))
            .with_color(content_color.into())
            .finish();
        let default_styles = UiComponentStyles {
            height: Some(22.),
            border_radius: Some(CornerRadius::with_all(Radius::Pixels(6.))),
            border_width: Some(0.),
            background: Some(background),
            padding: Some(Coords {
                top: 0.,
                bottom: 0.,
                left: 8.,
                right: 8.,
            }),
            ..Default::default()
        };
        let hover_styles = UiComponentStyles {
            background: Some(hover_background),
            ..default_styles
        };
        Button::new(
            mouse_state.clone(),
            default_styles,
            Some(hover_styles),
            Some(hover_styles),
            None,
        )
        .with_custom_label(content)
        .build()
        .on_click(move |ctx, _, _| ctx.dispatch_typed_action(NotesPanelAction::SetMode(mode)))
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn render_header(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let title = Text::new_inline("Notes".to_string(), appearance.ui_font_family(), 12.)
            .with_style(Properties::default().weight(Weight::Bold))
            .with_color(theme.sub_text_color(theme.background()).into())
            .finish();

        let right = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(self.render_mode_tab(
                "Edit",
                Mode::Edit,
                &self.mouse_states.edit_tab,
                appearance,
            ))
            .with_child(
                Container::new(self.render_mode_tab(
                    "Preview",
                    Mode::Preview,
                    &self.mouse_states.preview_tab,
                    appearance,
                ))
                .with_margin_left(2.)
                .with_margin_right(6.)
                .finish(),
            )
            .with_child(self.header_icon_button(
                Icon::MessageText,
                "Send selection, or the whole note, to chat",
                &self.mouse_states.send,
                |ctx| ctx.dispatch_typed_action(NotesPanelAction::SendToChat),
                appearance,
            ))
            .with_child(self.header_icon_button(
                Icon::X,
                "Close panel",
                &self.mouse_states.close,
                |ctx| ctx.dispatch_typed_action(WorkspaceAction::ToggleNotesPanel),
                appearance,
            ))
            .finish();

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(title)
                    .with_child(right)
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(16.)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    fn render_search_row(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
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
        let mut row = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(Shrinkable::new(1., search).finish());
        if let Some(label) = self.match_label(app) {
            row.add_child(
                Container::new(
                    Text::new_inline(label, appearance.ui_font_family(), 11.)
                        .with_color(theme.hint_text_color(theme.background()).into())
                        .finish(),
                )
                .with_margin_left(8.)
                .finish(),
            );
        }
        row.add_child(
            Container::new(self.header_icon_button(
                Icon::ChevronUp,
                "Previous match",
                &self.mouse_states.previous_match,
                |ctx| ctx.dispatch_typed_action(NotesPanelAction::Step(Step::Previous)),
                appearance,
            ))
            .with_margin_left(4.)
            .finish(),
        );
        row.add_child(self.header_icon_button(
            Icon::ChevronDown,
            "Next match",
            &self.mouse_states.next_match,
            |ctx| ctx.dispatch_typed_action(NotesPanelAction::Step(Step::Next)),
            appearance,
        ));
        Container::new(row.finish())
            .with_horizontal_padding(12.)
            .with_vertical_padding(4.)
            .finish()
    }

    fn render_preview(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let text = self.editor.as_ref(app).buffer_text(app);
        let content: Box<dyn Element> = if text.trim().is_empty() {
            Text::new(
                "Nothing here yet".to_string(),
                appearance.ui_font_family(),
                BODY_FONT_SIZE,
            )
            .with_color(theme.hint_text_color(theme.background()).into())
            .finish()
        } else {
            self.render_markdown(
                &text,
                theme.main_text_color(theme.background()).into(),
                appearance,
            )
        };
        NewScrollable::vertical(
            SingleAxisConfig::Clipped {
                handle: self.preview_scroll.clone(),
                child: Container::new(content)
                    .with_horizontal_padding(16.)
                    .with_vertical_padding(8.)
                    .finish(),
            },
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            Fill::None,
        )
        .finish()
    }

    fn render_markdown(
        &self,
        text: &str,
        color: ColorU,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        match markdown_parser::parse_markdown(text) {
            Ok(formatted_text) => FormattedTextElement::new(
                formatted_text,
                BODY_FONT_SIZE,
                appearance.ui_font_family(),
                appearance.monospace_font_family(),
                color,
                Default::default(),
            )
            .with_line_height_ratio(DEFAULT_UI_LINE_HEIGHT_RATIO)
            .finish(),
            Err(err) => {
                log::warn!("Couldn't render notes as markdown: {err}");
                Text::new(
                    text.to_string(),
                    appearance.ui_font_family(),
                    BODY_FONT_SIZE,
                )
                .soft_wrap(true)
                .with_color(color)
                .finish()
            }
        }
    }
}

impl Entity for NotesPanelView {
    type Event = NotesPanelEvent;
}

impl View for NotesPanelView {
    fn ui_name() -> &'static str {
        "NotesPanelView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let body = match self.mode {
            Mode::Edit => Container::new(ChildView::new(&self.editor).finish())
                .with_horizontal_padding(16.)
                .with_vertical_padding(8.)
                .finish(),
            Mode::Preview => self.render_preview(app),
        };
        let mut column = Flex::column()
            .with_main_axis_size(MainAxisSize::Max)
            .with_child(self.render_header(app))
            .with_child(self.render_search_row(app))
            .with_child(Shrinkable::new(1., body).finish());
        if let Some(status) = &self.status {
            column.add_child(
                Container::new(
                    Text::new(status.clone(), appearance.ui_font_family(), 11.)
                        .soft_wrap(true)
                        .with_color(theme.ui_error_color())
                        .finish(),
                )
                .with_horizontal_padding(16.)
                .with_vertical_padding(6.)
                .finish(),
            );
        }
        column.finish()
    }

    fn on_window_closed(&mut self, ctx: &mut ViewContext<Self>) {
        self.is_visible = false;
        self.stop_polling();
        if let Some(timer) = self.save_timer.take() {
            timer.abort();
        }
        // A background save would be dropped with the view, so this one write stays on the
        // calling thread.
        if let (true, Some(store)) = (self.dirty, &self.store) {
            let text = self.editor.as_ref(ctx).buffer_text(ctx);
            if let Err(err) = save_merged(store, &self.base_text, text) {
                log::warn!("Couldn't save notes on close: {err}");
            }
        }
    }
}

impl TypedActionView for NotesPanelView {
    type Action = NotesPanelAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            NotesPanelAction::SetMode(mode) => {
                self.mode = *mode;
                if *mode == Mode::Edit {
                    ctx.focus(&self.editor);
                }
                ctx.notify();
            }
            NotesPanelAction::SendToChat => self.send_to_chat(ctx),
            NotesPanelAction::Step(step) => self.step_match(*step, ctx),
        }
    }
}
