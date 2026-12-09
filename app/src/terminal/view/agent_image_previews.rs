//! Hover previews for images pasted into CLI agents (shown by the agent as `[Image #N]`) and for
//! previewable file links.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pathfinder_geometry::vector::{Vector2F, vec2f};
use unicode_width::UnicodeWidthStr;
use warp_core::ui::appearance::Appearance;
use warp_features::FeatureFlag;
use warp_terminal::model::grid::grid_handler::Link;
use warp_terminal::model::grid::{Dimensions as _, RespectDisplayedOutput};
use warp_terminal::model::index::Point;
use warp_terminal::model::secrets::RespectObfuscatedSecrets;
use warpui::assets::asset_cache::{AssetCache, AssetSource, LocalFileContentVersion};
use warpui::r#async::Timer;
use warpui::clipboard::ClipboardContent;
use warpui::elements::{
    Border, ChildAnchor, ConstrainedBox, Container, CornerRadius, Image, OffsetPositioning,
    PositionedElementAnchor, PositionedElementOffsetBounds, Radius, Stack,
};
use warpui::image_cache::{CacheOption, ImageType};
use warpui::{AppContext, Element, SingletonEntity, ViewContext};

use super::{GridHighlightedLink, TerminalView};
use crate::terminal::model::terminal_model::WithinModel;
use crate::workspace::WorkspaceAction;

const TOKEN_PREFIX: &str = "[Image #";
const MAX_BOUND_IMAGES: usize = 50;
const MAX_PENDING_IMAGES: usize = 10;
/// The agent renders the `[Image #N]` token asynchronously after reading the clipboard, so the
/// grid is re-scanned this many times, `SCAN_INTERVAL` apart, before a pending image is dropped.
const MAX_SCANS: u32 = 15;
const SCAN_INTERVAL: Duration = Duration::from_millis(200);
/// Rows from the bottom of the agent's output that are scanned for tokens.
const SCAN_ROWS: usize = 200;
const MAX_PREVIEW_WIDTH: f32 = 320.;
const MAX_PREVIEW_HEIGHT: f32 = 240.;
const MAX_CACHED_FILE_PREVIEWS: usize = 200;
#[cfg(target_os = "macos")]
const QUICK_LOOK_TIMEOUT: Duration = Duration::from_secs(10);

/// An `[Image #N]` token located within a single grid row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ImageToken {
    pub number: u32,
    pub start_col: usize,
    /// Inclusive.
    pub end_col: usize,
}

/// Returns the numbers of every `[Image #N]` token in `text`.
pub(super) fn image_token_numbers(text: &str) -> impl Iterator<Item = u32> + '_ {
    image_tokens(text).map(|(_, number)| number)
}

/// Returns the byte range and number of every `[Image #N]` token in `text`.
fn image_tokens(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, u32)> + '_ {
    text.match_indices(TOKEN_PREFIX).filter_map(|(start, _)| {
        let digits_start = start + TOKEN_PREFIX.len();
        let rest = &text[digits_start..];
        let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits_len == 0 || rest.as_bytes().get(digits_len) != Some(&b']') {
            return None;
        }
        let number = rest[..digits_len].parse().ok()?;
        Some((start..digits_start + digits_len + 1, number))
    })
}

/// Returns the token covering grid column `col` of a row whose text is `row_text`.
pub(super) fn image_token_at_column(row_text: &str, col: usize) -> Option<ImageToken> {
    image_tokens(row_text).find_map(|(range, number)| {
        let start_col = row_text[..range.start].width();
        let end_col = start_col + row_text[range].width() - 1;
        (start_col..=end_col).contains(&col).then_some(ImageToken {
            number,
            start_col,
            end_col,
        })
    })
}

/// Scales `size` down (never up) to fit within `max`, preserving its aspect ratio.
pub(super) fn fit_within(size: Vector2F, max: Vector2F) -> Vector2F {
    if size.x() <= 0. || size.y() <= 0. {
        return max;
    }
    let scale = (max.x() / size.x()).min(max.y() / size.y()).min(1.);
    size * scale
}

/// An image that can be shown in a preview popover.
#[derive(Debug, Clone)]
pub(super) struct PreviewImage {
    pub source: AssetSource,
    /// Intrinsic size in pixels.
    pub size: Vector2F,
}

#[derive(Debug, Clone)]
pub(super) struct CapturedImage {
    slot: usize,
    size: Vector2F,
}

#[derive(Debug)]
struct PendingImage {
    image: CapturedImage,
    numbers_visible_at_capture: BTreeSet<u32>,
}

/// Images pasted into the current CLI agent session, keyed by the number the agent assigned them.
#[derive(Debug, Default)]
pub(super) struct AgentImageStore {
    pending: VecDeque<PendingImage>,
    bound: HashMap<u32, CapturedImage>,
    bind_order: VecDeque<u32>,
    scans_remaining: u32,
}

impl AgentImageStore {
    /// Returns the lowest asset slot not used by a pending or bound image. There are at most
    /// `MAX_BOUND_IMAGES + MAX_PENDING_IMAGES` live images, so slot reuse bounds the asset memory
    /// held per terminal view.
    pub fn next_free_slot(&self) -> usize {
        let used: HashSet<usize> = self
            .pending
            .iter()
            .map(|pending| pending.image.slot)
            .chain(self.bound.values().map(|image| image.slot))
            .collect();
        (0..).find(|slot| !used.contains(slot)).unwrap_or_default()
    }

    /// Holds `image` until the agent's number for it is observed. `numbers_visible_at_capture`
    /// excludes tokens that were already on screen from being bound to it.
    pub fn add_pending(
        &mut self,
        slot: usize,
        size: Vector2F,
        numbers_visible_at_capture: BTreeSet<u32>,
    ) {
        if self.pending.len() >= MAX_PENDING_IMAGES {
            self.pending.pop_front();
        }
        self.pending.push_back(PendingImage {
            image: CapturedImage { slot, size },
            numbers_visible_at_capture,
        });
        self.scans_remaining = MAX_SCANS;
    }

    /// Binds pending images, oldest first, to the largest visible numbers that are neither bound
    /// nor were visible when the oldest pending image was captured.
    pub fn bind_visible(&mut self, visible: &BTreeSet<u32>) {
        let Some(oldest) = self.pending.front() else {
            return;
        };
        let candidates: Vec<u32> = visible
            .iter()
            .copied()
            .filter(|number| {
                !self.bound.contains_key(number)
                    && !oldest.numbers_visible_at_capture.contains(number)
            })
            .collect();
        let count = candidates.len().min(self.pending.len());
        for &number in &candidates[candidates.len() - count..] {
            let Some(pending) = self.pending.pop_front() else {
                break;
            };
            self.bind(number, pending.image);
        }
    }

    fn bind(&mut self, number: u32, image: CapturedImage) {
        if self.bound.len() >= MAX_BOUND_IMAGES
            && let Some(oldest) = self.bind_order.pop_front()
        {
            self.bound.remove(&oldest);
        }
        self.bound.insert(number, image);
        self.bind_order.push_back(number);
    }

    /// Records a finished scan and returns whether another scan should be scheduled. Pending
    /// images are dropped once the scan budget runs out.
    pub fn finish_scan(&mut self) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        self.scans_remaining = self.scans_remaining.saturating_sub(1);
        if self.scans_remaining == 0 {
            self.pending.clear();
            return false;
        }
        true
    }

    pub fn image(&self, number: u32) -> Option<&CapturedImage> {
        self.bound.get(&number)
    }

    pub fn has_bound_images(&self) -> bool {
        !self.bound.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FilePreviewKind {
    /// Decodable by Warp's image pipeline, so the file is shown as is.
    Image,
    /// Rendered to a PNG thumbnail by Quick Look (macOS only).
    QuickLookThumbnail,
}

/// Returns how a file at `path` can be previewed, based on its extension.
pub(super) fn file_preview_kind(path: &Path) -> Option<FilePreviewKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Some(FilePreviewKind::Image),
        "heic" | "heif" | "bmp" | "tif" | "tiff" | "svg" | "pdf" | "doc" | "docx" | "xls"
        | "xlsx" | "ppt" | "pptx" | "key" | "pages" | "numbers" | "rtf" | "psd" | "mov" | "mp4"
        | "m4v"
            if cfg!(target_os = "macos") =>
        {
            Some(FilePreviewKind::QuickLookThumbnail)
        }
        _ => None,
    }
}

/// Per-view state for agent image and file previews.
#[derive(Default)]
pub(super) struct AgentImagePreviews {
    store: AgentImageStore,
    scan_scheduled: bool,
    file_previews: HashMap<PathBuf, PreviewImage>,
    file_previews_in_flight: HashSet<PathBuf>,
}

impl AgentImagePreviews {
    pub fn clear_agent_images(&mut self) {
        self.store.clear();
    }
}

fn image_size(bytes: &[u8]) -> Option<Vector2F> {
    let (width, height) = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    Some(vec2f(width as f32, height as f32))
}

fn file_image_size(path: &Path) -> Option<Vector2F> {
    match image::image_dimensions(path) {
        Ok((width, height)) => Some(vec2f(width as f32, height as f32)),
        Err(err) => {
            log::debug!("Could not read preview image dimensions for {path:?}: {err}");
            None
        }
    }
}

async fn load_file_preview(path: PathBuf) -> Option<PreviewImage> {
    match file_preview_kind(&path)? {
        FilePreviewKind::Image => {
            let size = file_image_size(&path)?;
            let content_version = LocalFileContentVersion::for_path(&path);
            Some(PreviewImage {
                source: AssetSource::LocalFile {
                    path: path.to_string_lossy().into_owned(),
                    content_version,
                },
                size,
            })
        }
        FilePreviewKind::QuickLookThumbnail => quick_look_thumbnail(&path).await,
    }
}

#[cfg(target_os = "macos")]
async fn quick_look_thumbnail(path: &Path) -> Option<PreviewImage> {
    use std::hash::{DefaultHasher, Hash, Hasher};

    use command::Stdio;
    use command::r#async::Command;
    use futures::future::{Either, select};

    let metadata = std::fs::metadata(path).ok()?;
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    metadata.modified().ok().hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    let output_dir = warp_core::paths::cache_dir()
        .join("agent_previews")
        .join(format!("{:016x}", hasher.finish()));
    let mut thumbnail_name = path.file_name()?.to_os_string();
    thumbnail_name.push(".png");
    let thumbnail = output_dir.join(thumbnail_name);

    if !thumbnail.exists() {
        if let Err(err) = std::fs::create_dir_all(&output_dir) {
            log::warn!("Failed to create preview cache dir {output_dir:?}: {err}");
            return None;
        }
        let mut command = Command::new("/usr/bin/qlmanage");
        command
            .args(["-t", "-s", "512", "-o"])
            .arg(&output_dir)
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let status = command.status();
        match select(Box::pin(status), Box::pin(Timer::after(QUICK_LOOK_TIMEOUT))).await {
            Either::Left((Ok(_), _)) => {}
            Either::Left((Err(err), _)) => {
                log::warn!("Failed to run qlmanage for {path:?}: {err}");
                return None;
            }
            Either::Right(_) => {
                log::warn!("qlmanage timed out generating a thumbnail for {path:?}");
                return None;
            }
        }
        if !thumbnail.exists() {
            log::debug!("qlmanage produced no thumbnail for {path:?}");
            return None;
        }
    }

    let size = file_image_size(&thumbnail)?;
    Some(PreviewImage {
        source: AssetSource::LocalFile {
            path: thumbnail.to_string_lossy().into_owned(),
            content_version: None,
        },
        size,
    })
}

#[cfg(not(target_os = "macos"))]
async fn quick_look_thumbnail(_path: &Path) -> Option<PreviewImage> {
    None
}

fn render_preview_image(preview: &PreviewImage, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    let size = fit_within(preview.size, vec2f(MAX_PREVIEW_WIDTH, MAX_PREVIEW_HEIGHT));
    Container::new(
        ConstrainedBox::new(
            Image::new(preview.source.clone(), CacheOption::BySize)
                .contain()
                .finish(),
        )
        .with_width(size.x())
        .with_height(size.y())
        .finish(),
    )
    .with_uniform_padding(4.)
    .with_background(theme.surface_1())
    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
    .with_border(Border::all(1.).with_border_fill(theme.outline()))
    .finish()
}

impl TerminalView {
    fn agent_image_asset_id(&self, slot: usize) -> String {
        format!("agent-image-preview-{}-{slot}", self.view_id)
    }

    /// Captures the image in `content`, which is about to be pasted into the CLI agent, so it can
    /// be previewed once the agent shows its `[Image #N]` token.
    pub(super) fn capture_agent_image_for_preview(
        &mut self,
        content: &ClipboardContent,
        ctx: &mut ViewContext<Self>,
    ) {
        if !FeatureFlag::LocalOnlyNoAccount.is_enabled() {
            return;
        }
        let Some((bytes, size)) = content
            .images
            .iter()
            .flatten()
            .find_map(|image| Some((&image.data, image_size(&image.data)?)))
        else {
            return;
        };

        let slot = self.agent_image_previews.store.next_free_slot();
        let asset_id = self.agent_image_asset_id(slot);
        AssetCache::handle(ctx).update(ctx, |asset_cache, ctx| {
            asset_cache.insert_raw_asset_bytes::<ImageType>(asset_id, bytes, ctx);
        });
        let visible = self.visible_agent_image_numbers();
        self.agent_image_previews
            .store
            .add_pending(slot, size, visible);
        self.schedule_agent_image_scan(ctx);
    }

    fn schedule_agent_image_scan(&mut self, ctx: &mut ViewContext<Self>) {
        if self.agent_image_previews.scan_scheduled {
            return;
        }
        self.agent_image_previews.scan_scheduled = true;
        ctx.spawn(Timer::after(SCAN_INTERVAL), |me, _, ctx| {
            me.agent_image_previews.scan_scheduled = false;
            let visible = me.visible_agent_image_numbers();
            let previews = &mut me.agent_image_previews;
            previews.store.bind_visible(&visible);
            if previews.store.finish_scan() {
                me.schedule_agent_image_scan(ctx);
            }
        });
    }

    /// Returns the numbers of the `[Image #N]` tokens in the bottom of the CLI agent's output.
    fn visible_agent_image_numbers(&self) -> BTreeSet<u32> {
        let text = {
            let model = self.model.lock();
            let grid = if model.is_alt_screen_active() {
                model.alt_screen().grid_handler()
            } else {
                model
                    .block_list()
                    .active_block()
                    .output_grid()
                    .grid_handler()
            };
            let total_rows = grid.total_rows();
            if total_rows == 0 || grid.columns() == 0 {
                return BTreeSet::new();
            }
            grid.bounds_to_string(
                Point::new(total_rows.saturating_sub(SCAN_ROWS), 0),
                Point::new(total_rows - 1, grid.columns() - 1),
                false, /* include_esc_sequences */
                RespectObfuscatedSecrets::No,
                false, /* force_secrets_obfuscated */
                RespectDisplayedOutput::No,
            )
        };
        image_token_numbers(&text).collect()
    }

    /// Returns the link for a bound `[Image #N]` token at `position` within the already-locked
    /// `model`.
    pub(super) fn agent_image_link_at_point(
        &self,
        model: &crate::terminal::TerminalModel,
        position: &WithinModel<Point>,
    ) -> Option<GridHighlightedLink> {
        if !FeatureFlag::LocalOnlyNoAccount.is_enabled()
            || !self.agent_image_previews.store.has_bound_images()
        {
            return None;
        }
        let row = position.get_inner().row;
        let row_link = (*position).replace_inner(Link {
            range: Point::new(row, 0)..=Point::new(row, self.size_info.columns.saturating_sub(1)),
            is_empty: false,
        });
        let row_text = model.string_at_range(&row_link, RespectObfuscatedSecrets::No);
        let token = image_token_at_column(&row_text, position.get_inner().col)?;
        self.agent_image_previews.store.image(token.number)?;
        Some(GridHighlightedLink::AgentImage {
            link: (*position).replace_inner(Link {
                range: Point::new(row, token.start_col)..=Point::new(row, token.end_col),
                is_empty: false,
            }),
            number: token.number,
        })
    }

    fn agent_image_preview(&self, number: u32) -> Option<PreviewImage> {
        let image = self.agent_image_previews.store.image(number)?;
        Some(PreviewImage {
            source: AssetSource::Raw {
                id: self.agent_image_asset_id(image.slot),
            },
            size: image.size,
        })
    }

    /// Starts loading a preview for the file at `path` if it is previewable.
    pub(super) fn request_file_preview(&mut self, path: &Path, ctx: &mut ViewContext<Self>) {
        if !FeatureFlag::LocalOnlyNoAccount.is_enabled()
            || file_preview_kind(path).is_none()
            || !self
                .agent_image_previews
                .file_previews_in_flight
                .insert(path.to_path_buf())
        {
            return;
        }
        let path = path.to_path_buf();
        ctx.spawn(load_file_preview(path.clone()), move |me, preview, ctx| {
            let previews = &mut me.agent_image_previews;
            previews.file_previews_in_flight.remove(&path);
            match preview {
                Some(preview) => {
                    if previews.file_previews.len() >= MAX_CACHED_FILE_PREVIEWS {
                        previews.file_previews.clear();
                    }
                    previews.file_previews.insert(path, preview);
                }
                None => {
                    previews.file_previews.remove(&path);
                }
            }
            ctx.notify();
        });
    }

    /// Returns the loaded preview for `link`, if any.
    pub(super) fn preview_for_link(&self, link: &GridHighlightedLink) -> Option<PreviewImage> {
        if !FeatureFlag::LocalOnlyNoAccount.is_enabled() {
            return None;
        }
        match link {
            GridHighlightedLink::AgentImage { number, .. } => self.agent_image_preview(*number),
            #[cfg(feature = "local_fs")]
            GridHighlightedLink::File(file_link) => self
                .agent_image_previews
                .file_previews
                .get(&file_link.get_inner().absolute_path)
                .cloned(),
            GridHighlightedLink::Url(_) | GridHighlightedLink::Hyperlink { .. } => None,
        }
    }

    /// Returns the hovered link if it should show a preview popover without being clicked. File
    /// previews only pop up on hover in CLI agent panes.
    pub(super) fn hovered_link_with_preview(
        &self,
        app: &AppContext,
    ) -> Option<GridHighlightedLink> {
        let link = self.highlighted_link.as_ref()?;
        let shows_on_hover = match link {
            GridHighlightedLink::AgentImage { .. } => true,
            #[cfg(feature = "local_fs")]
            GridHighlightedLink::File(_) => self.has_active_cli_agent_session(app),
            GridHighlightedLink::Url(_) | GridHighlightedLink::Hyperlink { .. } => false,
        };
        (shows_on_hover && self.preview_for_link(link).is_some()).then(|| link.clone())
    }

    /// Renders the hover preview popover above the hovered link.
    pub(super) fn render_hover_preview(
        &self,
        stack: &mut Stack,
        appearance: &Appearance,
        app: &AppContext,
    ) {
        let Some(preview) = self
            .hovered_link_with_preview(app)
            .and_then(|link| self.preview_for_link(&link))
        else {
            return;
        };
        stack.add_positioned_overlay_child(
            render_preview_image(&preview, appearance),
            OffsetPositioning::offset_from_save_position_element(
                "terminal_view:first_cell_in_link".to_owned(),
                vec2f(0., -2.),
                PositionedElementOffsetBounds::ParentByPosition,
                PositionedElementAnchor::TopLeft,
                ChildAnchor::BottomLeft,
            ),
        );
    }

    /// Renders the preview for `link` for use inside the link tooltip.
    pub(super) fn render_link_preview(
        &self,
        link: &GridHighlightedLink,
        appearance: &Appearance,
    ) -> Option<Box<dyn Element>> {
        self.preview_for_link(link)
            .map(|preview| render_preview_image(&preview, appearance))
    }

    pub(super) fn open_agent_image_in_lightbox(&self, number: u32, ctx: &mut ViewContext<Self>) {
        let Some(preview) = self.agent_image_preview(number) else {
            return;
        };
        ctx.dispatch_typed_action(&WorkspaceAction::OpenLightbox {
            images: vec![ui_components::lightbox::LightboxImage {
                source: ui_components::lightbox::LightboxImageSource::Resolved {
                    asset_source: preview.source,
                },
                description: Some(format!("Image #{number}")),
            }],
            initial_index: 0,
        });
    }
}

#[cfg(test)]
#[path = "agent_image_previews_tests.rs"]
mod tests;
