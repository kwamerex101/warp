//! App-wide owner of the panel's headless Chrome and its CDP connection, shared by every
//! window's browser panel. Chrome starts when the first panel registers and keeps running until
//! WarpOss quits or the user stops it; frames are streamed only while a panel is visible.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ::settings::Setting as _;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::future::BoxFuture;
use instant::Instant;
use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::{Vector2F, Vector2I, vec2f};
use serde_json::{Value, json};
use warp_core::paths::state_dir;
use warpui::assets::asset_cache::{AssetCache, AssetSource};
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::clipboard::{ClipboardContent, ImageData};
use warpui::image_cache::{CustomImageFormat, CustomImageHeader, ImageType};
use warpui::{Entity, EntityId, ModelContext, SingletonEntity};

use super::agents::{self, AgentStatus};
use super::cdp::{CdpEvent, DialogKind, FrameMeta};
use super::chrome::{
    PidFile, StartDecision, chrome_args, decide_start, find_chrome, launch_chrome, port_answers,
    process_args_contain, wait_until_ready,
};
use super::geometry::map_point;
use super::keys::{CdpKey, KeyInput, PanelCommand};
use super::session::CdpSession;
use super::targets::{FollowChange, TargetFollower};
use super::url::normalize_address;
use crate::workspace::panel_agents::panels_spec;
use crate::workspace::tab_settings::TabSettings;
use crate::workspace::view::imirror::SurfaceHandle;

/// Raw asset id the current frame is stored under. Every frame replaces the previous entry, so the
/// asset and image caches hold at most one frame.
const FRAME_ASSET_ID: &str = "browser-panel-frame";
const SCREENSHOT_FILENAME: &str = "browser-screenshot.png";
const BLANK_URL: &str = "about:blank";

const VIEWPORT_DEBOUNCE: Duration = Duration::from_millis(150);
const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a launch must have stayed connected for a later exit to count as a fresh failure.
const STABLE_RUN: Duration = Duration::from_secs(60);
/// How long to wait for discovery to report a page before opening a blank one.
const FIRST_PAGE_TIMEOUT: Duration = Duration::from_secs(3);
const KILL_SETTLE: Duration = Duration::from_millis(500);
const MAX_QUEUED_COMMANDS: usize = 256;
const SCREENCAST_QUALITY: u32 = 70;
/// How long the screencast must be quiet before a still replaces its 1x frame on a HiDPI screen.
const SHARPEN_DELAY: Duration = Duration::from_millis(250);
const FALLBACK_VIEWPORT: Viewport = Viewport {
    width: 800,
    height: 600,
    scale: 1.,
};
const FILE_UPLOAD_TOAST: &str = "File upload isn't supported in the panel yet";
const CHROME_STOPPED: &str = "Chrome stopped";
const NOTES_UNAVAILABLE: &str = "Couldn't find this app's executable to register the notes tools";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserStatus {
    Idle,
    Starting,
    Live,
    PortInUse,
    ChromeMissing,
    Error(String),
}

pub enum BrowserEvent {
    Changed,
    Screenshot(Result<ImageData, String>),
    Toast(String),
}

/// Points are panel-local and `image_rect` is where the current frame is drawn, in the same
/// coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseInput {
    Down {
        point: Vector2F,
        image_rect: RectF,
        click_count: u32,
    },
    Up {
        point: Vector2F,
        image_rect: RectF,
    },
    Move {
        point: Vector2F,
        image_rect: RectF,
    },
    Wheel {
        point: Vector2F,
        image_rect: RectF,
        dx: f32,
        dy: f32,
    },
}

/// A blocking JavaScript dialog waiting for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDialog {
    pub kind: DialogKind,
    pub message: String,
    pub default_prompt: String,
}

/// The page size Chrome should render at: CSS pixels plus the backing scale of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

/// A panel's size in logical points and its backing scale, as of its last paint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceMetrics {
    pub size: Vector2F,
    pub scale: f32,
}

/// The viewport follows the widest registered surface, so every panel can show the frame without
/// upscaling.
pub fn widest_viewport(surfaces: &[SurfaceMetrics]) -> Option<Viewport> {
    surfaces
        .iter()
        .filter(|surface| {
            surface.size.x().is_finite()
                && surface.size.y().is_finite()
                && surface.size.x() >= 1.
                && surface.size.y() >= 1.
                && surface.scale.is_finite()
                && surface.scale > 0.
        })
        .max_by(|a, b| a.size.x().total_cmp(&b.size.x()))
        .map(|surface| Viewport {
            width: surface.size.x().round() as u32,
            height: surface.size.y().round() as u32,
            scale: surface.scale,
        })
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScreencastPlan {
    Keep,
    Start(String),
    Stop(String),
    Switch { from: String, to: String },
}

/// The screencast runs on the followed page, and only while a panel is visible.
pub fn screencast_plan(
    has_surfaces: bool,
    page_session: Option<&str>,
    running: Option<&str>,
) -> ScreencastPlan {
    let wanted = page_session.filter(|_| has_surfaces);
    match (wanted, running) {
        (None, None) => ScreencastPlan::Keep,
        (Some(wanted), Some(running)) if wanted == running => ScreencastPlan::Keep,
        (Some(wanted), None) => ScreencastPlan::Start(wanted.to_owned()),
        (None, Some(running)) => ScreencastPlan::Stop(running.to_owned()),
        (Some(wanted), Some(running)) => ScreencastPlan::Switch {
            from: running.to_owned(),
            to: wanted.to_owned(),
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExitResponse {
    Relaunch,
    GiveUp,
}

/// Chrome is relaunched once after it exits; a second exit without a stable run in between is an
/// error the user has to retry.
#[derive(Debug, Default)]
pub struct RelaunchPolicy {
    relaunched: bool,
}

impl RelaunchPolicy {
    pub fn on_exit(&mut self) -> ExitResponse {
        if self.relaunched {
            ExitResponse::GiveUp
        } else {
            self.relaunched = true;
            ExitResponse::Relaunch
        }
    }

    pub fn reset(&mut self) {
        self.relaunched = false;
    }
}

#[derive(Debug, Default)]
pub struct DialogState {
    pending: Option<PendingDialog>,
}

impl DialogState {
    pub fn open(&mut self, dialog: PendingDialog) {
        self.pending = Some(dialog);
    }

    pub fn pending(&self) -> Option<&PendingDialog> {
        self.pending.as_ref()
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }

    /// Takes the pending dialog and returns the `Page.handleJavaScriptDialog` parameters that
    /// answer it, or `None` if no dialog is open.
    pub fn answer(&mut self, accept: bool, prompt_text: Option<String>) -> Option<Value> {
        let dialog = self.pending.take()?;
        let mut params = json!({ "accept": accept });
        if dialog.kind == DialogKind::Prompt {
            params["promptText"] = json!(prompt_text.unwrap_or(dialog.default_prompt));
        }
        Some(params)
    }
}

fn clamp_to_rect(point: Vector2F, rect: RectF) -> Vector2F {
    let (min, max) = (rect.origin(), rect.lower_right());
    vec2f(
        point.x().clamp(min.x(), max.x()),
        point.y().clamp(min.y(), max.y()),
    )
}

/// `Input.dispatchMouseEvent` parameters for `input`, or `None` when it falls outside the page.
/// `pressed` holds the click count while the button is down, so drags and the release keep
/// working after the pointer leaves the image.
pub fn mouse_command(
    input: &MouseInput,
    pressed: &mut Option<u32>,
    meta: &FrameMeta,
) -> Option<Value> {
    match *input {
        MouseInput::Down {
            point,
            image_rect,
            click_count,
        } => {
            let page = map_point(point, image_rect, meta)?;
            *pressed = Some(click_count);
            Some(json!({
                "type": "mousePressed", "x": page.x(), "y": page.y(),
                "button": "left", "buttons": 1, "clickCount": click_count,
            }))
        }
        MouseInput::Up { point, image_rect } => {
            let click_count = pressed.take()?;
            let page = map_point(clamp_to_rect(point, image_rect), image_rect, meta)?;
            Some(json!({
                "type": "mouseReleased", "x": page.x(), "y": page.y(),
                "button": "left", "buttons": 0, "clickCount": click_count,
            }))
        }
        MouseInput::Move { point, image_rect } => {
            let is_pressed = pressed.is_some();
            let point = if is_pressed {
                clamp_to_rect(point, image_rect)
            } else {
                point
            };
            let page = map_point(point, image_rect, meta)?;
            Some(json!({
                "type": "mouseMoved", "x": page.x(), "y": page.y(),
                "button": if is_pressed { "left" } else { "none" },
                "buttons": u32::from(is_pressed),
            }))
        }
        MouseInput::Wheel {
            point,
            image_rect,
            dx,
            dy,
        } => {
            let page = map_point(point, image_rect, meta)?;
            Some(json!({
                "type": "mouseWheel", "x": page.x(), "y": page.y(),
                "deltaX": dx, "deltaY": dy,
            }))
        }
    }
}

/// The key down and key up `Input.dispatchKeyEvent` parameters for `key`.
pub fn key_events(key: &CdpKey) -> [Value; 2] {
    let mut down = json!({
        "type": if key.text.is_some() { "keyDown" } else { "rawKeyDown" },
        "key": key.key,
        "code": key.code,
        "windowsVirtualKeyCode": key.windows_virtual_key_code,
        "nativeVirtualKeyCode": key.windows_virtual_key_code,
        "modifiers": key.modifiers,
    });
    if let Some(text) = &key.text {
        down["text"] = json!(text);
        down["unmodifiedText"] = json!(text);
    }
    if !key.commands.is_empty() {
        down["commands"] = json!(key.commands);
    }
    let up = json!({
        "type": "keyUp",
        "key": key.key,
        "code": key.code,
        "windowsVirtualKeyCode": key.windows_virtual_key_code,
        "nativeVirtualKeyCode": key.windows_virtual_key_code,
        "modifiers": key.modifiers,
    });
    [down, up]
}

/// Only web pages are remembered; internal and error pages would reopen to nothing useful.
pub fn should_persist_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Chrome's own command line is the destination, so a remembered value that could be read as a
/// flag never reaches it.
fn launch_url(remembered: &str) -> &str {
    if should_persist_url(remembered) {
        remembered
    } else {
        BLANK_URL
    }
}

fn agent_names(results: &[Result<&'static str, String>]) -> (Vec<&'static str>, Vec<String>) {
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for result in results {
        match result {
            Ok(name) => done.push(*name),
            Err(error) => failed.push(error.clone()),
        }
    }
    (done, failed)
}

pub(crate) fn agents_toast(
    results: &[Result<&'static str, String>],
    success: impl FnOnce(&str) -> String,
    failure: &str,
) -> String {
    if results.is_empty() {
        return "Claude Code and Codex weren't found on this Mac".to_owned();
    }
    let (done, failed) = agent_names(results);
    match failed.first() {
        Some(error) if done.is_empty() => format!("{failure}: {error}"),
        Some(error) => format!("{} (but {failure}: {error})", success(&done.join(" and "))),
        None => success(&done.join(" and ")),
    }
}

/// Combines the outcomes of registering two servers, each listing the agents in the same order.
fn merge_agent_results(
    browser: Vec<Result<&'static str, String>>,
    notes: Vec<Result<&'static str, String>>,
) -> Vec<Result<&'static str, String>> {
    browser
        .into_iter()
        .zip(notes)
        .map(|(browser, notes)| browser.and(notes))
        .collect()
}

/// An agent is connected only when both servers are registered.
fn merge_agent_status(browser: AgentStatus, notes: AgentStatus) -> AgentStatus {
    let both = |browser: Option<bool>, notes: Option<bool>| {
        browser.zip(notes).map(|(browser, notes)| browser && notes)
    };
    AgentStatus {
        claude: both(browser.claude, notes.claude),
        codex: both(browser.codex, notes.codex),
    }
}

pub fn connect_toast(results: &[Result<&'static str, String>]) -> String {
    agents_toast(
        results,
        |names| {
            format!(
                "Browser and notes tools added for {names}. Restart running agents to use them."
            )
        },
        "Couldn't add the browser and notes tools",
    )
}

pub fn disconnect_toast(results: &[Result<&'static str, String>]) -> String {
    agents_toast(
        results,
        |names| format!("Browser and notes tools removed for {names}."),
        "Couldn't remove the browser and notes tools",
    )
}

#[derive(Debug, PartialEq, Eq)]
enum NavigationPlan {
    Send,
    /// Hold the URL until a page is attached.
    Queue,
    QueueAndStart,
}

fn navigation_plan(has_page: bool, status: &BrowserStatus) -> NavigationPlan {
    if has_page {
        return NavigationPlan::Send;
    }
    match status {
        BrowserStatus::Idle | BrowserStatus::Error(_) => NavigationPlan::QueueAndStart,
        BrowserStatus::Starting
        | BrowserStatus::Live
        | BrowserStatus::PortInUse
        | BrowserStatus::ChromeMissing => NavigationPlan::Queue,
    }
}

/// Capturing a still on a HiDPI page can make Chrome emit a screencast frame that reports device
/// pixels as its CSS size, which would put clicks in the wrong place.
fn is_stray_scaled_frame(meta: &FrameMeta, applied: Option<Viewport>) -> bool {
    applied.is_some_and(|viewport| {
        viewport.scale > 1.
            && (meta.device_width - viewport.width as f32 * viewport.scale).abs() <= 1.
            && (meta.device_height - viewport.height as f32 * viewport.scale).abs() <= 1.
    })
}

struct DecodedFrame {
    size: Vector2I,
    bytes: Vec<u8>,
}

fn decode_frame(data_b64: &str, format: image::ImageFormat) -> Result<DecodedFrame, String> {
    let encoded = STANDARD.decode(data_b64).map_err(|err| err.to_string())?;
    let image = image::load_from_memory_with_format(&encoded, format)
        .map_err(|err| err.to_string())?
        .into_rgba8();
    let (width, height) = image.dimensions();
    let bytes = CustomImageHeader::prepend_custom_header(
        image.into_raw(),
        width,
        height,
        CustomImageFormat::Rgba,
    )
    .map_err(|err| format!("{err:?}"))?;
    Ok(DecodedFrame {
        size: Vector2I::new(width as i32, height as i32),
        bytes,
    })
}

fn notes_unavailable(
    browser: &[Result<&'static str, String>],
) -> Vec<Result<&'static str, String>> {
    browser
        .iter()
        .map(|_| Err(NOTES_UNAVAILABLE.to_owned()))
        .collect()
}

struct FrameSource {
    data_b64: String,
    format: image::ImageFormat,
    meta: Option<FrameMeta>,
}

/// What to do with the response to a queued command.
enum Reply {
    Ignore,
    Still {
        meta: Option<FrameMeta>,
        /// The screencast frame count when the still was requested.
        frames_seen: u64,
    },
    Screenshot,
    Selection {
        command: &'static str,
    },
    History {
        delta: i64,
    },
}

struct Queued {
    method: &'static str,
    params: Value,
    session: Option<String>,
    reply: Reply,
}

struct Started {
    session: Arc<CdpSession>,
    pid: u32,
    /// The page Chrome was launched on, or `None` if a running Chrome was adopted.
    launched_url: Option<String>,
}

enum StartError {
    ChromeMissing,
    PortInUse,
    Failed(String),
}

fn pid_t(pid: u32) -> Option<libc::pid_t> {
    // Pids 0 and 1 would address a whole process group or init.
    libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1)
}

fn pid_is_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    pid_t(pid).is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
}

fn signal_pid(pid: u32, signal: libc::c_int) {
    if let Some(pid) = pid_t(pid) {
        // SAFETY: sending a signal has no memory-safety preconditions.
        unsafe { libc::kill(pid, signal) };
    }
}

fn browser_dir() -> std::path::PathBuf {
    state_dir().join("browser")
}

async fn bring_up(remembered_url: String) -> Result<Started, StartError> {
    let chrome = find_chrome().ok_or(StartError::ChromeMissing)?;
    let dir = browser_dir();
    let profile = dir.join("profile");
    let pid_path = dir.join("chrome.pid");

    let pid_file = PidFile::read(&pid_path);
    let alive = pid_file.as_ref().is_some_and(|file| pid_is_alive(file.pid));
    let args_match = match &pid_file {
        Some(file) if alive => {
            process_args_contain(file.pid, &format!("--user-data-dir={}", profile.display())).await
        }
        _ => false,
    };
    let decision = decide_start(port_answers().await, pid_file.as_ref(), alive, args_match);
    let is_launch = decision != StartDecision::Adopt;
    let pid = match decision {
        StartDecision::PortInUse => return Err(StartError::PortInUse),
        StartDecision::Adopt => pid_file
            .map(|file| file.pid)
            .ok_or_else(|| StartError::Failed("Chrome's process id file disappeared".to_owned()))?,
        StartDecision::KillThenLaunch(stale) => {
            signal_pid(stale, libc::SIGKILL);
            Timer::after(KILL_SETTLE).await;
            launch(&chrome, &profile, &pid_path, &remembered_url).await?
        }
        StartDecision::Launch => launch(&chrome, &profile, &pid_path, &remembered_url).await?,
    };

    let session = CdpSession::connect_browser()
        .await
        .map_err(StartError::Failed)?;
    session
        .send(
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
            None,
        )
        .await
        .map_err(StartError::Failed)?;
    // Headless Chrome has no prompt UI, so anything outside the defaults stays denied.
    if let Err(err) = session
        .send("Browser.resetPermissions", json!({}), None)
        .await
    {
        log::debug!("Browser.resetPermissions failed: {err}");
    }
    Ok(Started {
        session: Arc::new(session),
        pid,
        launched_url: is_launch.then(|| launch_url(&remembered_url).to_owned()),
    })
}

async fn launch(
    chrome: &Path,
    profile: &Path,
    pid_path: &Path,
    remembered_url: &str,
) -> Result<u32, StartError> {
    std::fs::create_dir_all(profile)
        .map_err(|err| StartError::Failed(format!("Couldn't create Chrome's profile: {err}")))?;
    let args = chrome_args(profile, launch_url(remembered_url));
    let pid = launch_chrome(chrome, &args)
        .await
        .map_err(StartError::Failed)?;
    let file = PidFile {
        pid,
        profile: profile.to_owned(),
    };
    if let Err(err) = file.write(pid_path) {
        log::warn!("Failed to write the Chrome pid file: {err}");
    }
    wait_until_ready(READY_TIMEOUT)
        .await
        .map_err(StartError::Failed)?;
    Ok(pid)
}

fn interactive_path(ctx: &mut ModelContext<BrowserModel>) -> BoxFuture<'static, Option<String>> {
    #[cfg(feature = "local_tty")]
    {
        crate::terminal::local_shell::LocalShellState::interactive_path_env_var(ctx)
    }
    #[cfg(not(feature = "local_tty"))]
    {
        let _ = ctx;
        futures::FutureExt::boxed(futures::future::ready(None))
    }
}

fn surface_metrics(surface: &SurfaceHandle) -> Option<SurfaceMetrics> {
    let surface = surface.borrow();
    let size = surface.local_bounds()?.size();
    let pixel_width = surface.pixel_width()?;
    (size.x() > 0.).then(|| SurfaceMetrics {
        size,
        scale: pixel_width / size.x(),
    })
}

fn replace_task(slot: &mut Option<SpawnedFutureHandle>, task: SpawnedFutureHandle) {
    if let Some(previous) = slot.replace(task) {
        previous.abort();
    }
}

pub struct BrowserModel {
    surfaces: HashMap<EntityId, SurfaceHandle>,
    status: BrowserStatus,
    url: String,
    /// Bumped whenever the connection is torn down so results of superseded work are dropped.
    generation: u64,
    session: Option<Arc<CdpSession>>,
    chrome_pid: Option<u32>,
    connected_at: Option<Instant>,
    relaunch: RelaunchPolicy,
    follower: TargetFollower,
    /// CDP session id of the followed page.
    page_session: Option<String>,
    /// CDP session id the screencast currently runs on.
    screencast_session: Option<String>,
    /// The viewport the panels want, which the page catches up to after the debounce.
    target_viewport: Option<Viewport>,
    applied_viewport: Option<Viewport>,
    frame_size: Option<Vector2I>,
    frame_meta: Option<FrameMeta>,
    screencast_frames: u64,
    /// An address entered while no page was attached.
    pending_navigation: Option<String>,
    decoding: bool,
    /// The newest frame that arrived while another was decoding; older ones are dropped.
    pending_frame: Option<FrameSource>,
    queue: VecDeque<Queued>,
    in_flight: bool,
    mouse_pressed: Option<u32>,
    dialog: DialogState,
    agent_status: Option<AgentStatus>,
    startup_task: Option<SpawnedFutureHandle>,
    event_task: Option<SpawnedFutureHandle>,
    viewport_task: Option<SpawnedFutureHandle>,
    first_page_task: Option<SpawnedFutureHandle>,
    sharpen_task: Option<SpawnedFutureHandle>,
}

impl Entity for BrowserModel {
    type Event = BrowserEvent;
}

impl SingletonEntity for BrowserModel {}

impl BrowserModel {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        let url = (*TabSettings::as_ref(ctx).browser_last_url).clone();
        Self {
            surfaces: HashMap::new(),
            status: BrowserStatus::Idle,
            url,
            generation: 0,
            session: None,
            chrome_pid: None,
            connected_at: None,
            relaunch: RelaunchPolicy::default(),
            follower: TargetFollower::new(),
            page_session: None,
            screencast_session: None,
            target_viewport: None,
            applied_viewport: None,
            frame_size: None,
            frame_meta: None,
            screencast_frames: 0,
            pending_navigation: None,
            decoding: false,
            pending_frame: None,
            queue: VecDeque::new(),
            in_flight: false,
            mouse_pressed: None,
            dialog: DialogState::default(),
            agent_status: None,
            startup_task: None,
            event_task: None,
            viewport_task: None,
            first_page_task: None,
            sharpen_task: None,
        }
    }

    pub fn status(&self) -> &BrowserStatus {
        &self.status
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The asset the newest frame is stored under, once one has been decoded.
    pub fn current_frame_asset(&self) -> Option<AssetSource> {
        self.frame_size.map(|_| AssetSource::Raw {
            id: FRAME_ASSET_ID.to_owned(),
        })
    }

    pub fn frame_size(&self) -> Option<Vector2I> {
        self.frame_size
    }

    pub fn pending_dialog(&self) -> Option<&PendingDialog> {
        self.dialog.pending()
    }

    pub fn agent_status(&self) -> Option<AgentStatus> {
        self.agent_status
    }

    /// Registers a visible panel surface. Chrome starts with the first one of a launch; the
    /// screencast runs while any is registered. Registering an id again is harmless.
    pub fn register_surface(
        &mut self,
        panel_id: EntityId,
        surface: SurfaceHandle,
        ctx: &mut ModelContext<Self>,
    ) {
        let is_new = self.surfaces.insert(panel_id, surface).is_none();
        if is_new {
            if self.status == BrowserStatus::Idle {
                self.start(ctx);
            }
            if self.agent_status.is_none() {
                self.refresh_agent_status(ctx);
            }
        }
        self.refresh_viewport(ctx);
        self.sync_screencast(ctx);
    }

    pub fn unregister_surface(&mut self, panel_id: EntityId, ctx: &mut ModelContext<Self>) {
        if self.surfaces.remove(&panel_id).is_none() {
            return;
        }
        self.mouse_pressed = None;
        self.refresh_viewport(ctx);
        self.sync_screencast(ctx);
    }

    /// Re-measures the registered surfaces. Surfaces only know their size after painting, so a
    /// panel calls this after layout changes. The page catches up after a short debounce.
    pub fn refresh_viewport(&mut self, ctx: &mut ModelContext<Self>) {
        let metrics: Vec<_> = self.surfaces.values().filter_map(surface_metrics).collect();
        let Some(desired) = widest_viewport(&metrics) else {
            return;
        };
        if self.target_viewport == Some(desired) {
            return;
        }
        self.target_viewport = Some(desired);
        if self.page_session.is_none() {
            return;
        }
        if self.applied_viewport.is_none() {
            self.apply_viewport(ctx);
            return;
        }
        let generation = self.generation;
        let task = ctx.spawn(Timer::after(VIEWPORT_DEBOUNCE), move |me, _, ctx| {
            if me.generation == generation {
                me.viewport_task = None;
                me.apply_viewport(ctx);
            }
        });
        replace_task(&mut self.viewport_task, task);
    }

    pub fn navigate(&mut self, input: &str, ctx: &mut ModelContext<Self>) {
        let Some(url) = normalize_address(input) else {
            return;
        };
        if self.url != url {
            self.url.clone_from(&url);
            ctx.emit(BrowserEvent::Changed);
        }
        match navigation_plan(self.page_session.is_some(), &self.status) {
            NavigationPlan::Send => self.send_navigate(&url, ctx),
            NavigationPlan::Queue => self.pending_navigation = Some(url),
            NavigationPlan::QueueAndStart => {
                self.pending_navigation = Some(url);
                self.start(ctx);
            }
        }
    }

    fn send_navigate(&mut self, url: &str, ctx: &mut ModelContext<Self>) {
        self.enqueue_page("Page.navigate", json!({ "url": url }), Reply::Ignore, ctx);
    }

    pub fn reload(&mut self, ctx: &mut ModelContext<Self>) {
        self.enqueue_page("Page.reload", json!({}), Reply::Ignore, ctx);
    }

    pub fn back(&mut self, ctx: &mut ModelContext<Self>) {
        self.enqueue_page(
            "Page.getNavigationHistory",
            json!({}),
            Reply::History { delta: -1 },
            ctx,
        );
    }

    pub fn forward(&mut self, ctx: &mut ModelContext<Self>) {
        self.enqueue_page(
            "Page.getNavigationHistory",
            json!({}),
            Reply::History { delta: 1 },
            ctx,
        );
    }

    /// Input is dropped while a resize is waiting to be applied, so a click never lands on a
    /// page laid out for the old size.
    pub fn send_mouse(&mut self, event: MouseInput, ctx: &mut ModelContext<Self>) {
        let Some(meta) = self.frame_meta else {
            return;
        };
        if self.target_viewport != self.applied_viewport {
            return;
        }
        if let Some(params) = mouse_command(&event, &mut self.mouse_pressed, &meta) {
            self.enqueue_page("Input.dispatchMouseEvent", params, Reply::Ignore, ctx);
        }
    }

    pub fn send_key(&mut self, input: KeyInput, ctx: &mut ModelContext<Self>) {
        match input {
            KeyInput::InsertText(text) => {
                self.enqueue_page(
                    "Input.insertText",
                    json!({ "text": text }),
                    Reply::Ignore,
                    ctx,
                );
            }
            KeyInput::Key(key) => {
                for params in key_events(&key) {
                    self.enqueue_page("Input.dispatchKeyEvent", params, Reply::Ignore, ctx);
                }
            }
            KeyInput::PanelCommand(command) => self.run_panel_command(command, ctx),
            KeyInput::PassToApp => {}
        }
    }

    fn run_panel_command(&mut self, command: PanelCommand, ctx: &mut ModelContext<Self>) {
        match command {
            PanelCommand::Copy => self.read_selection("copy", ctx),
            PanelCommand::Cut => self.read_selection("cut", ctx),
            PanelCommand::Paste => {
                let text = ctx.clipboard().read().plain_text;
                if !text.is_empty() {
                    self.enqueue_page(
                        "Input.insertText",
                        json!({ "text": text }),
                        Reply::Ignore,
                        ctx,
                    );
                }
            }
            PanelCommand::Reload => self.reload(ctx),
            PanelCommand::Back => self.back(ctx),
            PanelCommand::Forward => self.forward(ctx),
            // The panel owns the address bar.
            PanelCommand::FocusAddressBar => {}
        }
    }

    /// Headless Chrome is not connected to the macOS pasteboard, so the selection is read from
    /// the page and written to the system clipboard before the editing command runs.
    fn read_selection(&mut self, command: &'static str, ctx: &mut ModelContext<Self>) {
        const SELECTION: &str = "(() => { const el = document.activeElement; \
            if (el && typeof el.selectionStart === 'number' && el.selectionStart !== el.selectionEnd) \
            { return el.value.substring(el.selectionStart, el.selectionEnd); } \
            return String(window.getSelection()); })()";
        self.enqueue_page(
            "Runtime.evaluate",
            json!({ "expression": SELECTION, "returnByValue": true }),
            Reply::Selection { command },
            ctx,
        );
    }

    pub fn answer_dialog(
        &mut self,
        accept: bool,
        prompt_text: Option<String>,
        ctx: &mut ModelContext<Self>,
    ) {
        let Some(params) = self.dialog.answer(accept, prompt_text) else {
            return;
        };
        self.enqueue_page("Page.handleJavaScriptDialog", params, Reply::Ignore, ctx);
        ctx.emit(BrowserEvent::Changed);
    }

    /// Captures the page as PNG and reports it through [`BrowserEvent::Screenshot`].
    pub fn capture_screenshot(&mut self, ctx: &mut ModelContext<Self>) {
        if self.page_session.is_none() {
            ctx.emit(BrowserEvent::Screenshot(Err(
                "The browser isn't ready".to_owned()
            )));
            return;
        }
        self.enqueue_page(
            "Page.captureScreenshot",
            json!({ "format": "png" }),
            Reply::Screenshot,
            ctx,
        );
    }

    /// Stops Chrome. It stays stopped until the next panel registers or [`Self::retry`].
    pub fn stop_browser(&mut self, ctx: &mut ModelContext<Self>) {
        self.reset_connection();
        self.pending_navigation = None;
        self.kill_chrome();
        self.status = BrowserStatus::Idle;
        self.relaunch.reset();
        ctx.emit(BrowserEvent::Changed);
    }

    /// Kills Chrome when the app quits.
    pub fn shutdown(&mut self) {
        self.kill_chrome();
    }

    fn kill_chrome(&mut self) {
        if let Some(pid) = self.chrome_pid.take() {
            signal_pid(pid, libc::SIGTERM);
            if let Err(err) = std::fs::remove_file(browser_dir().join("chrome.pid")) {
                log::debug!("Failed to remove the Chrome pid file: {err}");
            }
        }
    }

    /// Starts over after an error, or after the user installs Chrome or frees the port.
    pub fn retry(&mut self, ctx: &mut ModelContext<Self>) {
        self.relaunch.reset();
        self.start(ctx);
    }

    pub fn connect_agents(&mut self, ctx: &mut ModelContext<Self>) {
        let path = interactive_path(ctx);
        // One after the other, since both edit the same config files.
        ctx.spawn(
            async move {
                let path = path.await;
                let browser = agents::connect_agents(&agents::browser_spec(), path.clone()).await;
                let notes = match panels_spec() {
                    Some(spec) => agents::connect_agents(&spec, path).await,
                    None => notes_unavailable(&browser),
                };
                merge_agent_results(browser, notes)
            },
            |me, results, ctx| {
                ctx.emit(BrowserEvent::Toast(connect_toast(&results)));
                me.refresh_agent_status(ctx);
            },
        );
    }

    pub fn disconnect_agents(&mut self, ctx: &mut ModelContext<Self>) {
        let path = interactive_path(ctx);
        ctx.spawn(
            async move {
                let path = path.await;
                let browser =
                    agents::disconnect_agents(&agents::browser_spec(), path.clone()).await;
                let notes = match panels_spec() {
                    Some(spec) => agents::disconnect_agents(&spec, path).await,
                    None => notes_unavailable(&browser),
                };
                merge_agent_results(browser, notes)
            },
            |me, results, ctx| {
                ctx.emit(BrowserEvent::Toast(disconnect_toast(&results)));
                me.refresh_agent_status(ctx);
            },
        );
    }

    fn refresh_agent_status(&mut self, ctx: &mut ModelContext<Self>) {
        let path = interactive_path(ctx);
        ctx.spawn(
            async move {
                let path = path.await;
                let browser = agents::agent_status(&agents::browser_spec(), path.clone()).await;
                let notes = match panels_spec() {
                    Some(spec) => agents::agent_status(&spec, path).await,
                    None => AgentStatus {
                        claude: browser.claude.map(|_| false),
                        codex: browser.codex.map(|_| false),
                    },
                };
                merge_agent_status(browser, notes)
            },
            |me, status, ctx| {
                me.agent_status = Some(status);
                ctx.emit(BrowserEvent::Changed);
            },
        );
    }

    fn start(&mut self, ctx: &mut ModelContext<Self>) {
        self.reset_connection();
        self.status = BrowserStatus::Starting;
        ctx.emit(BrowserEvent::Changed);
        let generation = self.generation;
        let url = self.url.clone();
        let task = ctx.spawn(bring_up(url), move |me, result, ctx| {
            if me.generation != generation {
                return;
            }
            me.startup_task = None;
            match result {
                Ok(started) => me.on_started(started, ctx),
                Err(StartError::ChromeMissing) => me.fail(BrowserStatus::ChromeMissing, ctx),
                Err(StartError::PortInUse) => me.fail(BrowserStatus::PortInUse, ctx),
                Err(StartError::Failed(reason)) => {
                    log::warn!("Failed to start Chrome: {reason}");
                    me.fail(BrowserStatus::Error(reason), ctx);
                }
            }
        });
        replace_task(&mut self.startup_task, task);
    }

    fn fail(&mut self, status: BrowserStatus, ctx: &mut ModelContext<Self>) {
        self.status = status;
        ctx.emit(BrowserEvent::Changed);
    }

    fn on_started(&mut self, started: Started, ctx: &mut ModelContext<Self>) {
        self.chrome_pid = Some(started.pid);
        if self.pending_navigation == started.launched_url {
            self.pending_navigation = None;
        }
        self.connected_at = Some(Instant::now());
        let events = started.session.events();
        self.session = Some(started.session);
        self.pump_events(events, ctx);

        // Discovery reports existing pages as created targets; if none shows up, open one.
        let generation = self.generation;
        let task = ctx.spawn(Timer::after(FIRST_PAGE_TIMEOUT), move |me, _, ctx| {
            if me.generation == generation && me.follower.current().is_none() {
                me.first_page_task = None;
                me.open_blank_page(ctx);
            }
        });
        replace_task(&mut self.first_page_task, task);
    }

    /// Tears down everything tied to the current Chrome connection. Chrome itself keeps running.
    fn reset_connection(&mut self) {
        self.generation += 1;
        for task in [
            self.startup_task.take(),
            self.event_task.take(),
            self.viewport_task.take(),
            self.first_page_task.take(),
            self.sharpen_task.take(),
        ]
        .into_iter()
        .flatten()
        {
            task.abort();
        }
        self.session = None;
        self.connected_at = None;
        self.follower = TargetFollower::new();
        self.page_session = None;
        self.screencast_session = None;
        self.applied_viewport = None;
        self.frame_meta = None;
        self.decoding = false;
        self.pending_frame = None;
        self.queue.clear();
        self.in_flight = false;
        self.mouse_pressed = None;
        self.dialog.clear();
    }

    fn pump_events(
        &mut self,
        events: async_channel::Receiver<CdpEvent>,
        ctx: &mut ModelContext<Self>,
    ) {
        let generation = self.generation;
        let reader = events.clone();
        let task = ctx.spawn(
            async move { reader.recv().await.ok() },
            move |me, event, ctx| {
                if me.generation != generation {
                    return;
                }
                match event {
                    Some(event) => {
                        me.handle_event(event, ctx);
                        me.pump_events(events, ctx);
                    }
                    None => me.on_chrome_exited(ctx),
                }
            },
        );
        replace_task(&mut self.event_task, task);
    }

    fn on_chrome_exited(&mut self, ctx: &mut ModelContext<Self>) {
        log::warn!("The browser panel's Chrome exited");
        let was_stable = self
            .connected_at
            .is_some_and(|connected| connected.elapsed() >= STABLE_RUN);
        self.reset_connection();
        self.chrome_pid = None;
        if was_stable {
            self.relaunch.reset();
        }
        if self.surfaces.is_empty() {
            self.status = BrowserStatus::Idle;
            ctx.emit(BrowserEvent::Changed);
            return;
        }
        match self.relaunch.on_exit() {
            ExitResponse::Relaunch => self.start(ctx),
            ExitResponse::GiveUp => self.fail(BrowserStatus::Error(CHROME_STOPPED.to_owned()), ctx),
        }
    }

    fn is_page(&self, session_id: &Option<String>) -> bool {
        session_id.is_some() && *session_id == self.page_session
    }

    fn handle_event(&mut self, event: CdpEvent, ctx: &mut ModelContext<Self>) {
        match event {
            CdpEvent::ScreencastFrame {
                session_id,
                data_b64,
                frame_ack_id,
                meta,
            } => {
                self.enqueue(
                    "Page.screencastFrameAck",
                    json!({ "sessionId": frame_ack_id }),
                    session_id.clone(),
                    Reply::Ignore,
                    ctx,
                );
                if self.is_page(&session_id)
                    && self.screencast_session == session_id
                    && !is_stray_scaled_frame(&meta, self.applied_viewport)
                {
                    self.screencast_frames += 1;
                    self.schedule_sharpen(ctx);
                    self.queue_decode(
                        FrameSource {
                            data_b64,
                            format: image::ImageFormat::Jpeg,
                            meta: Some(meta),
                        },
                        ctx,
                    );
                }
            }
            CdpEvent::FrameNavigated {
                session_id,
                url,
                is_main,
            } => {
                if is_main && self.is_page(&session_id) {
                    self.set_url(url, ctx);
                }
            }
            CdpEvent::NavigatedWithinDocument { session_id, url } => {
                if self.is_page(&session_id) {
                    self.set_url(url, ctx);
                }
            }
            CdpEvent::TargetCreated(info) => {
                if let Some(target) = self.follower.on_created(&info) {
                    self.switch_to(target, ctx);
                }
                self.adopt_target_url(&info.target_id, info.url, ctx);
            }
            CdpEvent::TargetInfoChanged(info) => {
                if let Some(target) = self.follower.on_changed(&info) {
                    self.switch_to(target, ctx);
                }
                self.adopt_target_url(&info.target_id, info.url, ctx);
            }
            CdpEvent::TargetDestroyed { target_id } => {
                match self.follower.on_destroyed(&target_id) {
                    FollowChange::Unchanged => {}
                    FollowChange::Switch(target) => self.switch_to(target, ctx),
                    FollowChange::NeedBlank => {
                        self.drop_page();
                        self.open_blank_page(ctx);
                    }
                }
            }
            CdpEvent::JavascriptDialogOpening {
                session_id,
                kind,
                message,
                default_prompt,
            } => {
                if self.is_page(&session_id) {
                    self.dialog.open(PendingDialog {
                        kind,
                        message,
                        default_prompt,
                    });
                    ctx.emit(BrowserEvent::Changed);
                }
            }
            CdpEvent::FileChooserOpened { session_id } => {
                if self.is_page(&session_id) {
                    ctx.emit(BrowserEvent::Toast(FILE_UPLOAD_TOAST.to_owned()));
                }
            }
            CdpEvent::Other => {}
        }
    }

    fn adopt_target_url(&mut self, target_id: &str, url: String, ctx: &mut ModelContext<Self>) {
        if self.follower.current() == Some(target_id) {
            self.set_url(url, ctx);
        }
    }

    fn set_url(&mut self, url: String, ctx: &mut ModelContext<Self>) {
        // Until a queued navigation is sent, the page still reports where it was before.
        if self.pending_navigation.is_some() || self.url == url {
            return;
        }
        if should_persist_url(&url) {
            let remembered = url.clone();
            TabSettings::handle(ctx).update(ctx, |settings, ctx| {
                if let Err(err) = settings.browser_last_url.set_value(remembered, ctx) {
                    log::warn!("Failed to remember the browser URL: {err}");
                }
            });
        }
        self.url = url;
        ctx.emit(BrowserEvent::Changed);
    }

    fn open_blank_page(&mut self, ctx: &mut ModelContext<Self>) {
        self.enqueue(
            "Target.createTarget",
            json!({ "url": BLANK_URL }),
            None,
            Reply::Ignore,
            ctx,
        );
    }

    /// Forgets the followed page's session, stopping its screencast first.
    fn drop_page(&mut self) {
        self.page_session = None;
        self.screencast_session = None;
        self.applied_viewport = None;
        self.dialog.clear();
        self.mouse_pressed = None;
        if let Some(task) = self.sharpen_task.take() {
            task.abort();
        }
    }

    fn switch_to(&mut self, target_id: String, ctx: &mut ModelContext<Self>) {
        if let Some(old) = self.screencast_session.clone() {
            self.stop_screencast(old, ctx);
        }
        self.drop_page();
        let Some(session) = self.session.clone() else {
            return;
        };
        let generation = self.generation;
        let target = target_id.clone();
        ctx.spawn(
            async move {
                let page = session.attach_to_target(&target_id).await?;
                for method in ["Page.enable", "Runtime.enable"] {
                    session.send(method, json!({}), Some(page.clone())).await?;
                }
                // File uploads are not supported, so the chooser is intercepted to say so.
                if let Err(err) = session
                    .send(
                        "Page.setInterceptFileChooserDialog",
                        json!({ "enabled": true }),
                        Some(page.clone()),
                    )
                    .await
                {
                    log::debug!("Page.setInterceptFileChooserDialog failed: {err}");
                }
                Ok::<_, String>(page)
            },
            move |me, result, ctx| {
                if me.generation != generation || me.follower.current() != Some(target.as_str()) {
                    return;
                }
                match result {
                    Ok(page) => me.on_page_attached(page, ctx),
                    Err(err) => {
                        log::warn!("Failed to attach to the page: {err}");
                        me.fail(BrowserStatus::Error(err), ctx);
                    }
                }
            },
        );
    }

    fn on_page_attached(&mut self, page: String, ctx: &mut ModelContext<Self>) {
        self.page_session = Some(page);
        self.status = BrowserStatus::Live;
        ctx.emit(BrowserEvent::Changed);
        self.apply_viewport(ctx);
        if let Some(url) = self.pending_navigation.take() {
            self.send_navigate(&url, ctx);
        }
        self.sync_screencast(ctx);
    }

    fn apply_viewport(&mut self, ctx: &mut ModelContext<Self>) {
        let (Some(viewport), Some(_)) = (self.target_viewport, self.page_session.as_ref()) else {
            return;
        };
        if self.applied_viewport == Some(viewport) {
            return;
        }
        self.applied_viewport = Some(viewport);
        self.enqueue_page(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": viewport.width,
                "height": viewport.height,
                "deviceScaleFactor": viewport.scale,
                "mobile": false,
            }),
            Reply::Ignore,
            ctx,
        );
        // The screencast size is fixed when it starts, so a resize restarts it.
        if let Some(running) = self.screencast_session.clone() {
            self.stop_screencast(running.clone(), ctx);
            self.start_screencast(running, ctx);
        }
        self.request_still(ctx);
    }

    fn sync_screencast(&mut self, ctx: &mut ModelContext<Self>) {
        let plan = screencast_plan(
            !self.surfaces.is_empty(),
            self.page_session.as_deref(),
            self.screencast_session.as_deref(),
        );
        match plan {
            ScreencastPlan::Keep => {}
            ScreencastPlan::Start(page) => {
                self.start_screencast(page, ctx);
                self.request_still(ctx);
            }
            ScreencastPlan::Stop(page) => self.stop_screencast(page, ctx),
            ScreencastPlan::Switch { from, to } => {
                self.stop_screencast(from, ctx);
                self.start_screencast(to, ctx);
                self.request_still(ctx);
            }
        }
    }

    fn start_screencast(&mut self, page: String, ctx: &mut ModelContext<Self>) {
        let viewport = self.target_viewport.unwrap_or(FALLBACK_VIEWPORT);
        let max_width = (viewport.width as f32 * viewport.scale).ceil() as u32;
        let max_height = (viewport.height as f32 * viewport.scale).ceil() as u32;
        self.screencast_session = Some(page.clone());
        self.enqueue(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": SCREENCAST_QUALITY,
                "maxWidth": max_width,
                "maxHeight": max_height,
                "everyNthFrame": 1,
            }),
            Some(page),
            Reply::Ignore,
            ctx,
        );
    }

    fn stop_screencast(&mut self, page: String, ctx: &mut ModelContext<Self>) {
        if self.screencast_session.as_ref() == Some(&page) {
            self.screencast_session = None;
        }
        self.enqueue(
            "Page.stopScreencast",
            json!({}),
            Some(page),
            Reply::Ignore,
            ctx,
        );
    }

    /// One capture so a static page shows immediately after a (re)start or resize.
    fn request_still(&mut self, ctx: &mut ModelContext<Self>) {
        let meta = self.target_viewport.map(|viewport| FrameMeta {
            device_width: viewport.width as f32,
            device_height: viewport.height as f32,
            offset_top: 0.,
            page_scale_factor: 1.,
        });
        self.enqueue_page(
            "Page.captureScreenshot",
            json!({ "format": "jpeg", "quality": SCREENCAST_QUALITY }),
            Reply::Still {
                meta,
                frames_seen: self.screencast_frames,
            },
            ctx,
        );
    }

    /// Screencast frames are only ever 1x, so a sharp still follows once they stop.
    fn schedule_sharpen(&mut self, ctx: &mut ModelContext<Self>) {
        let is_hidpi = self
            .target_viewport
            .is_some_and(|viewport| viewport.scale > 1.);
        if !is_hidpi || self.surfaces.is_empty() {
            return;
        }
        let generation = self.generation;
        let task = ctx.spawn(Timer::after(SHARPEN_DELAY), move |me, _, ctx| {
            // A pending resize takes its own still once it is applied.
            if me.generation == generation && me.target_viewport == me.applied_viewport {
                me.sharpen_task = None;
                me.request_still(ctx);
            }
        });
        replace_task(&mut self.sharpen_task, task);
    }

    fn enqueue_page(
        &mut self,
        method: &'static str,
        params: Value,
        reply: Reply,
        ctx: &mut ModelContext<Self>,
    ) {
        let Some(page) = self.page_session.clone() else {
            return;
        };
        self.enqueue(method, params, Some(page), reply, ctx);
    }

    /// Commands go out one at a time so a mouse release never overtakes its press.
    fn enqueue(
        &mut self,
        method: &'static str,
        params: Value,
        session: Option<String>,
        reply: Reply,
        ctx: &mut ModelContext<Self>,
    ) {
        if self.queue.len() >= MAX_QUEUED_COMMANDS {
            self.queue.pop_front();
        }
        self.queue.push_back(Queued {
            method,
            params,
            session,
            reply,
        });
        self.pump(ctx);
    }

    fn pump(&mut self, ctx: &mut ModelContext<Self>) {
        if self.in_flight {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        let Some(Queued {
            method,
            params,
            session: target,
            reply,
        }) = self.queue.pop_front()
        else {
            return;
        };
        self.in_flight = true;
        let generation = self.generation;
        ctx.spawn(
            async move { (method, session.send(method, params, target).await, reply) },
            move |me, (method, result, reply), ctx| {
                if me.generation != generation {
                    return;
                }
                me.in_flight = false;
                match result {
                    Ok(value) => me.on_reply(reply, &value, ctx),
                    Err(err) => log::debug!("{method} failed: {err}"),
                }
                me.pump(ctx);
            },
        );
    }

    fn on_reply(&mut self, reply: Reply, result: &Value, ctx: &mut ModelContext<Self>) {
        match reply {
            Reply::Ignore => {}
            // A screencast frame that arrived since the request is newer than the still.
            Reply::Still { frames_seen, .. } if frames_seen != self.screencast_frames => {}
            Reply::Still { meta, .. } => {
                if let Some(data_b64) = result.get("data").and_then(Value::as_str) {
                    self.queue_decode(
                        FrameSource {
                            data_b64: data_b64.to_owned(),
                            format: image::ImageFormat::Jpeg,
                            meta,
                        },
                        ctx,
                    );
                }
            }
            Reply::Screenshot => ctx.emit(BrowserEvent::Screenshot(screenshot_from(result))),
            Reply::Selection { command } => {
                let selected = result
                    .pointer("/result/value")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !selected.is_empty() {
                    ctx.clipboard()
                        .write(ClipboardContent::plain_text(selected.to_owned()));
                }
                self.enqueue_page(
                    "Input.dispatchKeyEvent",
                    json!({ "type": "rawKeyDown", "commands": [command] }),
                    Reply::Ignore,
                    ctx,
                );
            }
            Reply::History { delta } => {
                let current = result.get("currentIndex").and_then(Value::as_i64);
                let entry = current
                    .and_then(|current| usize::try_from(current + delta).ok())
                    .and_then(|index| result.get("entries")?.get(index)?.get("id")?.as_i64());
                if let Some(entry_id) = entry {
                    self.enqueue_page(
                        "Page.navigateToHistoryEntry",
                        json!({ "entryId": entry_id }),
                        Reply::Ignore,
                        ctx,
                    );
                }
            }
        }
    }

    /// Decodes off the main thread, keeping only the newest frame while one is in flight.
    fn queue_decode(&mut self, source: FrameSource, ctx: &mut ModelContext<Self>) {
        if self.decoding {
            self.pending_frame = Some(source);
            return;
        }
        self.decoding = true;
        let generation = self.generation;
        let meta = source.meta;
        ctx.spawn(
            async move { decode_frame(&source.data_b64, source.format) },
            move |me, result, ctx| {
                if me.generation != generation {
                    return;
                }
                me.decoding = false;
                match result {
                    Ok(frame) => {
                        AssetCache::handle(ctx).update(ctx, |cache, ctx| {
                            cache.insert_raw_asset_bytes::<ImageType>(
                                FRAME_ASSET_ID.to_owned(),
                                &frame.bytes,
                                ctx,
                            );
                        });
                        me.frame_size = Some(frame.size);
                        me.frame_meta = meta;
                        ctx.emit(BrowserEvent::Changed);
                    }
                    Err(err) => log::debug!("Failed to decode a browser frame: {err}"),
                }
                if let Some(next) = me.pending_frame.take() {
                    me.queue_decode(next, ctx);
                }
            },
        );
    }
}

fn screenshot_from(result: &Value) -> Result<ImageData, String> {
    let data = result
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| "Chrome returned no screenshot".to_owned())?;
    let bytes = STANDARD
        .decode(data)
        .map_err(|err| format!("Couldn't read the screenshot: {err}"))?;
    Ok(ImageData {
        data: bytes,
        mime_type: "image/png".to_owned(),
        filename: Some(SCREENSHOT_FILENAME.to_owned()),
    })
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
