//! App-wide connection to iMirror, shared by every window's iMirror panel. It discovers or
//! launches iMirror and long-polls frames only while at least one panel is visible.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use instant::Instant;

use pathfinder_geometry::vector::Vector2I;
use warpui::assets::asset_cache::{AssetCache, AssetSource};
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::image_cache::ImageType;
use warpui::{Entity, EntityId, ModelContext, SingletonEntity};

use super::client::{
    self, ClientError, Connection, FrameResponse, InputEvent, InputOutcome, Status,
};
use super::surface::SurfaceHandle;

/// Raw asset id the current frame is stored under. Every frame replaces the previous entry, so the
/// asset and image caches hold at most one frame.
const FRAME_ASSET_ID: &str = "imirror-embed-frame";

const STATUS_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// A 204 that comes back faster than this means the server did not long-poll (no frame yet).
const MIN_LONG_POLL: Duration = Duration::from_millis(200);
const EMPTY_POLL_DELAY: Duration = Duration::from_millis(250);
/// Consecutive request failures after which the connection is dropped and rediscovered.
const FAILURES_BEFORE_RECONNECT: u32 = 3;
/// Connect attempts polled quickly after a launch (about 10 s of 500 ms polls), after which
/// iMirror is launched once more and further attempts back off.
const CONNECT_ATTEMPTS_PER_LAUNCH: u32 = 20;
const LAUNCH_POLL_INTERVAL: Duration = Duration::from_millis(500);
const MAX_LAUNCHES: u32 = 2;
const MAX_BACKOFF: Duration = Duration::from_secs(10);
const MAX_QUEUED_INPUTS: usize = 32;

const DEFAULT_MAX_WIDTH: u32 = 800;
const MIN_MAX_WIDTH: u32 = 64;
const MAX_MAX_WIDTH: u32 = 8192;
const MAX_WIDTH_STEP: u32 = 32;

/// What a panel should show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelStatus {
    NotInstalled,
    Starting,
    NoPhone,
    /// Frames are live but no input path is ready.
    ViewOnly,
    Live,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Connecting,
    NotInstalled,
    Connected,
}

pub fn panel_status(phase: Phase, status: Option<&Status>) -> PanelStatus {
    match (phase, status) {
        (Phase::NotInstalled, _) => PanelStatus::NotInstalled,
        (Phase::Idle | Phase::Connecting, _) | (Phase::Connected, None) => PanelStatus::Starting,
        (Phase::Connected, Some(status)) if !status.connected => PanelStatus::NoPhone,
        (Phase::Connected, Some(status)) if !status.control_ready => PanelStatus::ViewOnly,
        (Phase::Connected, Some(_)) => PanelStatus::Live,
    }
}

/// Rounds the widest visible surface up to a step so small resizes reuse the server's cached
/// encoding.
pub fn quantize_max_width(pixel_width: Option<f32>) -> u32 {
    let Some(width) = pixel_width.filter(|width| width.is_finite() && *width > 0.) else {
        return DEFAULT_MAX_WIDTH;
    };
    let width = width.ceil() as u32;
    width
        .div_ceil(MAX_WIDTH_STEP)
        .saturating_mul(MAX_WIDTH_STEP)
        .clamp(MIN_MAX_WIDTH, MAX_MAX_WIDTH)
}

fn backoff(failures: u32) -> Duration {
    let exponent = failures.saturating_sub(1).min(6);
    (Duration::from_millis(250) * 2u32.pow(exponent)).min(MAX_BACKOFF)
}

pub enum IMirrorModelEvent {
    Changed,
}

pub struct IMirrorModel {
    surfaces: HashMap<EntityId, SurfaceHandle>,
    phase: Phase,
    connection: Option<Arc<Connection>>,
    status: Option<Status>,
    frame_size: Option<Vector2I>,
    /// Seq of the last frame received over the current connection.
    last_seq: Option<u64>,
    /// Bumped when the loop stops so results of superseded requests are dropped.
    generation: u64,
    failures: u32,
    /// Launches since the last successful connection.
    launches: u32,
    connect_attempts: u32,
    connect_task: Option<SpawnedFutureHandle>,
    frame_task: Option<SpawnedFutureHandle>,
    status_task: Option<SpawnedFutureHandle>,
    retry_task: Option<SpawnedFutureHandle>,
    inputs: VecDeque<InputEvent>,
    input_in_flight: bool,
}

impl Entity for IMirrorModel {
    type Event = IMirrorModelEvent;
}

impl SingletonEntity for IMirrorModel {}

impl IMirrorModel {
    pub fn new(_ctx: &mut ModelContext<Self>) -> Self {
        Self {
            surfaces: HashMap::new(),
            phase: Phase::Idle,
            connection: None,
            status: None,
            frame_size: None,
            last_seq: None,
            generation: 0,
            failures: 0,
            launches: 0,
            connect_attempts: 0,
            connect_task: None,
            frame_task: None,
            status_task: None,
            retry_task: None,
            inputs: VecDeque::new(),
            input_in_flight: false,
        }
    }

    pub fn frame_source() -> AssetSource {
        AssetSource::Raw {
            id: FRAME_ASSET_ID.to_string(),
        }
    }

    /// The live connection, if iMirror is currently reachable.
    pub fn connection(&self) -> Option<Arc<Connection>> {
        match self.phase {
            Phase::Connected => self.connection.clone(),
            Phase::Idle | Phase::Connecting | Phase::NotInstalled => None,
        }
    }

    pub fn frame_size(&self) -> Option<Vector2I> {
        self.frame_size
    }

    pub fn panel_status(&self) -> PanelStatus {
        panel_status(self.phase, self.status.as_ref())
    }

    /// Registers or unregisters a visible panel surface. The frame loop runs while any is visible.
    pub fn set_surface_visible(
        &mut self,
        view_id: EntityId,
        surface: Option<SurfaceHandle>,
        ctx: &mut ModelContext<Self>,
    ) {
        match surface {
            Some(surface) => {
                self.surfaces.insert(view_id, surface);
            }
            None => {
                self.surfaces.remove(&view_id);
            }
        }
        match (self.surfaces.is_empty(), self.phase) {
            (false, Phase::Idle) => self.start(ctx),
            (true, Phase::Connecting | Phase::Connected | Phase::NotInstalled) => self.stop(ctx),
            (false, Phase::Connecting | Phase::Connected | Phase::NotInstalled)
            | (true, Phase::Idle) => {}
        }
    }

    /// Restarts discovery and launch, e.g. after the user installs iMirror.
    pub fn retry(&mut self, ctx: &mut ModelContext<Self>) {
        if self.surfaces.is_empty() {
            return;
        }
        self.stop(ctx);
        self.start(ctx);
    }

    fn start(&mut self, ctx: &mut ModelContext<Self>) {
        self.phase = Phase::Connecting;
        self.failures = 0;
        self.launches = 0;
        self.connect_attempts = 0;
        ctx.emit(IMirrorModelEvent::Changed);
        self.connect(ctx);
    }

    fn stop(&mut self, ctx: &mut ModelContext<Self>) {
        self.generation += 1;
        for task in [
            self.connect_task.take(),
            self.frame_task.take(),
            self.status_task.take(),
            self.retry_task.take(),
        ]
        .into_iter()
        .flatten()
        {
            task.abort();
        }
        self.phase = Phase::Idle;
        self.inputs.clear();
        self.input_in_flight = false;
        ctx.emit(IMirrorModelEvent::Changed);
    }

    fn connect(&mut self, ctx: &mut ModelContext<Self>) {
        let generation = self.generation;
        let task = ctx.spawn(
            async move {
                let discovery = client::read_discovery().map_err(|err| err.to_string())?;
                let connection = Connection::new(discovery).map_err(|err| err.to_string())?;
                let status = connection.status().await.map_err(|err| err.to_string())?;
                Ok::<_, String>((connection, status))
            },
            move |me, result, ctx| {
                if me.generation != generation {
                    return;
                }
                me.connect_task = None;
                match result {
                    Ok((connection, status)) => me.on_connected(connection, status, ctx),
                    Err(reason) => me.on_connect_failed(&reason, ctx),
                }
            },
        );
        replace_task(&mut self.connect_task, task);
    }

    fn on_connected(
        &mut self,
        connection: Connection,
        status: Status,
        ctx: &mut ModelContext<Self>,
    ) {
        log::info!("Connected to iMirror (pid {})", connection.pid());
        self.connection = Some(Arc::new(connection));
        self.status = Some(status);
        self.phase = Phase::Connected;
        self.failures = 0;
        self.launches = 0;
        self.connect_attempts = 0;
        self.last_seq = None;
        ctx.emit(IMirrorModelEvent::Changed);
        self.poll_frame(ctx);
        self.schedule_status_poll(ctx);
        self.pump_inputs(ctx);
    }

    fn on_connect_failed(&mut self, reason: &str, ctx: &mut ModelContext<Self>) {
        log::debug!("iMirror is not reachable: {reason}");
        let should_launch = self.launches == 0
            || (self.launches < MAX_LAUNCHES
                && self.connect_attempts >= CONNECT_ATTEMPTS_PER_LAUNCH);
        if should_launch {
            self.launches += 1;
            self.connect_attempts = 0;
            self.launch(ctx);
            return;
        }
        self.connect_attempts += 1;
        let delay = if self.connect_attempts < CONNECT_ATTEMPTS_PER_LAUNCH {
            LAUNCH_POLL_INTERVAL
        } else {
            backoff(self.connect_attempts - CONNECT_ATTEMPTS_PER_LAUNCH + 1)
        };
        self.schedule_retry(delay, Self::connect, ctx);
    }

    fn launch(&mut self, ctx: &mut ModelContext<Self>) {
        let generation = self.generation;
        let task = ctx.spawn(client::launch(true), move |me, result, ctx| {
            if me.generation != generation {
                return;
            }
            me.connect_task = None;
            match result {
                Ok(()) => me.schedule_retry(LAUNCH_POLL_INTERVAL, Self::connect, ctx),
                Err(err) => {
                    log::warn!("Failed to launch iMirror: {err}");
                    me.phase = Phase::NotInstalled;
                    ctx.emit(IMirrorModelEvent::Changed);
                }
            }
        });
        replace_task(&mut self.connect_task, task);
    }

    fn max_frame_width(&self) -> u32 {
        let widest = self
            .surfaces
            .values()
            .filter_map(|surface| surface.borrow().pixel_width())
            .reduce(f32::max);
        quantize_max_width(widest)
    }

    fn poll_frame(&mut self, ctx: &mut ModelContext<Self>) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let generation = self.generation;
        let after = self.last_seq;
        let max_width = self.max_frame_width();
        let started_at = Instant::now();
        let task = ctx.spawn(
            async move { connection.frame(after, max_width).await },
            move |me, result, ctx| {
                if me.generation != generation {
                    return;
                }
                me.frame_task = None;
                match result {
                    Ok(FrameResponse::Frame(frame)) => {
                        me.failures = 0;
                        me.last_seq = Some(frame.seq);
                        me.frame_size = Some(frame.size);
                        AssetCache::handle(ctx).update(ctx, |cache, ctx| {
                            cache.insert_raw_asset_bytes::<ImageType>(
                                FRAME_ASSET_ID.to_string(),
                                &frame.bytes,
                                ctx,
                            );
                        });
                        ctx.emit(IMirrorModelEvent::Changed);
                        me.poll_frame(ctx);
                    }
                    Ok(FrameResponse::Unchanged) => {
                        me.failures = 0;
                        if started_at.elapsed() < MIN_LONG_POLL {
                            me.schedule_retry(EMPTY_POLL_DELAY, Self::poll_frame, ctx);
                        } else {
                            me.poll_frame(ctx);
                        }
                    }
                    Err(err) => me.on_request_failed(&err, ctx),
                }
            },
        );
        replace_task(&mut self.frame_task, task);
    }

    fn on_request_failed(&mut self, err: &ClientError, ctx: &mut ModelContext<Self>) {
        self.failures += 1;
        log::debug!(
            "iMirror frame request failed ({} in a row): {err}",
            self.failures
        );
        if self.failures < FAILURES_BEFORE_RECONNECT {
            self.schedule_retry(backoff(self.failures), Self::poll_frame, ctx);
            return;
        }
        self.connection = None;
        self.status = None;
        self.phase = Phase::Connecting;
        self.inputs.clear();
        if let Some(task) = self.status_task.take() {
            task.abort();
        }
        ctx.emit(IMirrorModelEvent::Changed);
        self.schedule_retry(backoff(self.failures), Self::connect, ctx);
    }

    fn schedule_retry(
        &mut self,
        delay: Duration,
        then: fn(&mut Self, &mut ModelContext<Self>),
        ctx: &mut ModelContext<Self>,
    ) {
        let generation = self.generation;
        let task = ctx.spawn(Timer::after(delay), move |me, _, ctx| {
            if me.generation == generation {
                me.retry_task = None;
                then(me, ctx);
            }
        });
        replace_task(&mut self.retry_task, task);
    }

    fn schedule_status_poll(&mut self, ctx: &mut ModelContext<Self>) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let generation = self.generation;
        let task = ctx.spawn(
            async move {
                Timer::after(STATUS_POLL_INTERVAL).await;
                connection.status().await
            },
            move |me, result, ctx| {
                if me.generation != generation || me.phase != Phase::Connected {
                    return;
                }
                me.status_task = None;
                match result {
                    Ok(status) => {
                        // A restarted iMirror numbers frames from zero again.
                        if me.last_seq.is_some_and(|seq| status.frame_seq < seq) {
                            me.last_seq = None;
                        }
                        if me.status.as_ref() != Some(&status) {
                            me.status = Some(status);
                            ctx.emit(IMirrorModelEvent::Changed);
                        }
                    }
                    // The frame loop owns reconnecting; a failed status probe only waits.
                    Err(err) => log::debug!("iMirror status request failed: {err}"),
                }
                me.schedule_status_poll(ctx);
            },
        );
        replace_task(&mut self.status_task, task);
    }

    /// Queues `event` for delivery. Inputs are dropped while not connected so stale taps never
    /// replay later.
    pub fn send_input(&mut self, event: InputEvent, ctx: &mut ModelContext<Self>) {
        if self.phase != Phase::Connected {
            return;
        }
        if self.inputs.len() >= MAX_QUEUED_INPUTS {
            self.inputs.pop_front();
        }
        self.inputs.push_back(event);
        self.pump_inputs(ctx);
    }

    /// Sends queued inputs one at a time so they reach the phone in order.
    fn pump_inputs(&mut self, ctx: &mut ModelContext<Self>) {
        if self.input_in_flight {
            return;
        }
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let Some(event) = self.inputs.pop_front() else {
            return;
        };
        self.input_in_flight = true;
        let generation = self.generation;
        ctx.spawn(
            async move { connection.send_input(&event).await },
            move |me, result, ctx| {
                if me.generation != generation {
                    return;
                }
                me.input_in_flight = false;
                match result {
                    Ok(InputOutcome::Accepted) => {}
                    Ok(InputOutcome::NotReady) => {
                        // Transient (control not ready, or mid-rotation); show view-only until
                        // the next status poll and drop what was queued behind it.
                        me.inputs.clear();
                        if let Some(status) = me.status.as_mut()
                            && status.control_ready
                        {
                            status.control_ready = false;
                            ctx.emit(IMirrorModelEvent::Changed);
                        }
                    }
                    Err(err) => log::warn!("Failed to send input to iMirror: {err}"),
                }
                me.pump_inputs(ctx);
            },
        );
    }

    /// Shows iMirror's own window (`embed active: false`), launching it if no server is reachable.
    pub fn open_in_imirror(&mut self, ctx: &mut ModelContext<Self>) {
        let connection = self.connection.clone();
        ctx.spawn(
            async move {
                if let Some(connection) = connection {
                    match connection.set_embed_active(false).await {
                        Ok(()) => return Ok(()),
                        Err(err) => log::warn!("Failed to show iMirror's window: {err}"),
                    }
                }
                client::launch(false).await
            },
            |_, result, _| {
                if let Err(err) = result {
                    log::warn!("Failed to open iMirror: {err}");
                }
            },
        );
    }
}

fn replace_task(slot: &mut Option<SpawnedFutureHandle>, task: SpawnedFutureHandle) {
    if let Some(previous) = slot.replace(task) {
        previous.abort();
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
