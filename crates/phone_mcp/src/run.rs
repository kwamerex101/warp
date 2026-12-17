//! The loop that carries out a list of steps on the phone and reports how it went.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::ser::{Serialize, SerializeMap, Serializer};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::capture::{slug, to_jpeg, unix_millis};
use crate::guards::{Progress, StuckReason, is_irreversible};
use crate::steps::{Key, Step};
use crate::wda::{Button, Find, Target, Transport, Wda, WdaError};

const POLL_INTERVAL: Duration = Duration::from_millis(150);
const STALE_TAP_ATTEMPTS: u32 = 3;
const GESTURE_SETTLE: Duration = Duration::from_millis(450);
const TAP_FIND_LIMIT: Duration = Duration::from_secs(5);
const FINAL_CAPTURE_LIMIT: Duration = Duration::from_secs(10);

pub(crate) struct RunRequest {
    pub goal: String,
    pub steps: Vec<Step>,
    pub timeout: Duration,
    pub include_text: bool,
    pub full_screenshot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunStatus {
    Done,
    Stuck(StuckReason),
    Failed(String),
    NeedsSetup(String),
    NeedsConfirmation(String),
}

impl RunStatus {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Stuck(_) => "stuck",
            Self::Failed(_) => "failed",
            Self::NeedsSetup(_) => "needs_setup",
            Self::NeedsConfirmation(_) => "needs_confirmation",
        }
    }

    pub(crate) fn reason(&self) -> Option<String> {
        match self {
            Self::Done => None,
            Self::Stuck(reason) => Some(reason.to_string()),
            Self::Failed(reason) | Self::NeedsSetup(reason) | Self::NeedsConfirmation(reason) => {
                Some(reason.clone())
            }
        }
    }
}

impl Serialize for RunStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let reason = self.reason();
        let mut map = serializer.serialize_map(Some(1 + usize::from(reason.is_some())))?;
        map.serialize_entry("status", self.as_str())?;
        if let Some(reason) = reason {
            map.serialize_entry("reason", &reason)?;
        }
        map.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct StepLog {
    pub index: usize,
    pub step: String,
    /// "find" when the step located an element by its text, "rule" for a fixed action.
    pub way: &'static str,
    pub ms: u64,
    pub ok: bool,
    pub detail: String,
}

pub(crate) struct RunResult {
    pub status: RunStatus,
    pub steps: Vec<StepLog>,
    pub final_jpeg: Option<Vec<u8>>,
    pub final_png: Option<Vec<u8>>,
    pub screenshots: Vec<PathBuf>,
    pub text: Option<String>,
    pub total_ms: u64,
    pub capture_ms: u64,
}

enum StepError {
    /// The run ends at once with no retry: WebDriverAgent is gone, or the target is ambiguous.
    Abort(String),
    Failed(String),
    NeedsConfirmation(String),
}

impl From<WdaError> for StepError {
    fn from(error: WdaError) -> Self {
        match error {
            WdaError::Unreachable(_) => Self::Abort(error.to_string()),
            WdaError::SessionLost => Self::Abort(
                "WebDriverAgent session lost: it kept rejecting a fresh session".to_owned(),
            ),
            WdaError::Http { .. } | WdaError::Malformed(_) | WdaError::StaleElement => {
                Self::Failed(error.to_string())
            }
        }
    }
}

/// What the run has produced so far, kept outside the run future so a timeout cannot lose it.
struct Recorder {
    steps: Vec<StepLog>,
    screenshots: Vec<PathBuf>,
    folder: PathBuf,
    in_flight: Option<InFlight>,
    /// When the screen should be still after the last action.
    settle_until: Option<Instant>,
}

struct InFlight {
    log: StepLog,
    started: Instant,
    acting: bool,
}

pub(crate) async fn run<T: Transport>(
    wda: &Wda<T>,
    req: RunRequest,
    settle: Duration,
    runs_dir: &Path,
) -> RunResult {
    let run_started = Instant::now();
    let mut recorder = Recorder {
        steps: Vec::new(),
        screenshots: Vec::new(),
        folder: runs_dir.join(format!("{}-{}", slug(&req.goal), unix_millis())),
        in_flight: None,
        settle_until: None,
    };
    let status = match timeout(req.timeout, drive(wda, &req, settle, &mut recorder)).await {
        Ok(status) => status,
        Err(_) => {
            if let Some(InFlight {
                mut log,
                started,
                acting,
            }) = recorder.in_flight.take()
            {
                log.ms = elapsed_ms(started);
                log.detail = if acting {
                    "timed out; outcome unknown"
                } else {
                    "timed out"
                }
                .to_owned();
                recorder.steps.push(log);
            }
            RunStatus::Failed(format!("timed out after {} s", req.timeout.as_secs_f64()))
        }
    };

    let mut capture_ms = 0;
    let capture = match status {
        RunStatus::NeedsSetup(_) => FinalCapture::default(),
        RunStatus::Done
        | RunStatus::Stuck(_)
        | RunStatus::Failed(_)
        | RunStatus::NeedsConfirmation(_) => {
            wait_to_settle(recorder.settle_until).await;
            let capture_started = Instant::now();
            let keep_png = req.full_screenshot || status != RunStatus::Done;
            let capture =
                match timeout(FINAL_CAPTURE_LIMIT, capture_final(wda, &req, keep_png)).await {
                    Ok(capture) => capture,
                    Err(_) => {
                        log::warn!("capturing the final screen timed out");
                        FinalCapture::default()
                    }
                };
            capture_ms = elapsed_ms(capture_started);
            capture
        }
    };

    RunResult {
        status,
        steps: recorder.steps,
        final_jpeg: capture.jpeg,
        final_png: capture.png,
        screenshots: recorder.screenshots,
        text: capture.text,
        total_ms: elapsed_ms(run_started),
        capture_ms,
    }
}

async fn drive<T: Transport>(
    wda: &Wda<T>,
    req: &RunRequest,
    settle: Duration,
    recorder: &mut Recorder,
) -> RunStatus {
    match wda.locked().await {
        Ok(true) => return RunStatus::NeedsSetup("unlock the phone".to_owned()),
        Ok(false) => {}
        Err(error) => {
            return match StepError::from(error) {
                StepError::Abort(message) | StepError::Failed(message) => {
                    RunStatus::Failed(message)
                }
                StepError::NeedsConfirmation(label) => RunStatus::NeedsConfirmation(label),
            };
        }
    }
    let mut progress = Progress::new();
    for (position, step) in req.steps.iter().enumerate() {
        let index = position + 1;
        loop {
            if needs_still(step) {
                wait_to_settle(recorder.settle_until).await;
            }
            let started = Instant::now();
            let mut log = StepLog {
                index,
                step: describe(step),
                way: way(step),
                ms: 0,
                ok: false,
                detail: String::new(),
            };
            recorder.in_flight = Some(InFlight {
                log: log.clone(),
                started,
                acting: acts(step),
            });
            let outcome = run_step(wda, step, recorder).await;
            recorder.in_flight = None;
            log.ms = elapsed_ms(started);
            log.ok = outcome.is_ok();
            match outcome {
                Ok(()) => {
                    recorder.steps.push(log);
                    if acts(step) {
                        recorder.settle_until = Some(Instant::now() + settle_after(step, settle));
                    }
                    break;
                }
                Err(StepError::NeedsConfirmation(label)) => {
                    log.detail = format!("needs confirmation for \"{label}\"");
                    recorder.steps.push(log);
                    return RunStatus::NeedsConfirmation(label);
                }
                Err(StepError::Abort(message)) => {
                    log.detail.clone_from(&message);
                    recorder.steps.push(log);
                    return RunStatus::Failed(message);
                }
                Err(StepError::Failed(message)) => {
                    log.detail = message;
                    recorder.steps.push(log);
                    if let Some(reason) = progress.step_failed(index) {
                        return RunStatus::Stuck(reason);
                    }
                }
            }
        }
    }
    RunStatus::Done
}

async fn wait_to_settle(until: Option<Instant>) {
    if let Some(until) = until {
        sleep_until(until).await;
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// A failed request that may have changed the phone. It ends the run, because repeating it could
/// type or tap twice.
fn outcome_unknown(step: &Step, error: WdaError) -> StepError {
    StepError::Abort(format!("{}: outcome unknown after {error}", describe(step)))
}

async fn run_step<T: Transport>(
    wda: &Wda<T>,
    step: &Step,
    recorder: &mut Recorder,
) -> Result<(), StepError> {
    match step {
        Step::OpenUrl(url) => wda
            .open_url(url)
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::Launch(bundle_id) => wda
            .launch(bundle_id)
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::Terminate(bundle_id) => wda
            .terminate(bundle_id)
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::Tap { target, confirm } => tap(wda, step, target, *confirm).await?,
        Step::Type(text) => wda
            .type_text(text)
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::Key {
            key: Key::Return,
            confirm,
        } => {
            if !confirm
                && let Some(label) = wda
                    .return_key_labels()
                    .await?
                    .into_iter()
                    .find(|label| is_irreversible(label))
            {
                return Err(StepError::NeedsConfirmation(label));
            }
            wda.type_text("\n")
                .await
                .map_err(|error| outcome_unknown(step, error))?;
        }
        Step::Key {
            key: Key::Delete, ..
        } => wda
            .type_text("\u{8}")
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::Home => wda
            .press(Button::Home)
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::Back => wda
            .back()
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::Swipe(direction) => wda
            .swipe(*direction)
            .await
            .map_err(|error| outcome_unknown(step, error))?,
        Step::WaitFor { text, timeout } => match find_until(wda, text, *timeout).await? {
            Find::One(_) | Find::Ambiguous(_) => {}
            Find::None => {
                return Err(StepError::Failed(format!(
                    "\"{text}\" did not appear within {} s",
                    timeout.as_secs_f64()
                )));
            }
        },
        Step::Screenshot => save_screenshot(wda, recorder).await?,
    }
    Ok(())
}

enum TapError {
    /// The element left the screen before WDA could act on it; nothing was tapped.
    Stale,
    Step(StepError),
}

impl<E: Into<StepError>> From<E> for TapError {
    fn from(error: E) -> Self {
        Self::Step(error.into())
    }
}

/// Taps `target`, finding it again when it leaves the screen before the tap lands.
async fn tap<T: Transport>(
    wda: &Wda<T>,
    step: &Step,
    target: &str,
    confirm: bool,
) -> Result<(), StepError> {
    for attempt in 1..=STALE_TAP_ATTEMPTS {
        match tap_once(wda, step, target, confirm).await {
            Ok(()) => return Ok(()),
            Err(TapError::Step(error)) => return Err(error),
            Err(TapError::Stale) if attempt < STALE_TAP_ATTEMPTS => sleep(POLL_INTERVAL).await,
            Err(TapError::Stale) => {}
        }
    }
    Err(StepError::Failed(format!(
        "\"{target}\" kept leaving the screen; it was not tapped"
    )))
}

fn stale_or<T>(result: Result<T, WdaError>) -> Result<T, TapError> {
    match result {
        Err(WdaError::StaleElement) => Err(TapError::Stale),
        other => Ok(other?),
    }
}

async fn tap_once<T: Transport>(
    wda: &Wda<T>,
    step: &Step,
    target: &str,
    confirm: bool,
) -> Result<(), TapError> {
    let mut found = match find_until(wda, target, TAP_FIND_LIMIT).await? {
        Find::One(found) => found,
        Find::None => {
            return Err(StepError::Failed(format!(
                "\"{target}\" not found within {} s",
                TAP_FIND_LIMIT.as_secs()
            ))
            .into());
        }
        Find::Ambiguous(labels) => {
            return Err(StepError::Abort(format!(
                "ambiguous target \"{target}\": {}",
                labels.join(", ")
            ))
            .into());
        }
    };
    if found.matches > 1 {
        let text = shown_text(&found);
        if confirm || is_irreversible(target) || is_irreversible(&text) {
            match stale_or(wda.single_control(&found.ids).await)? {
                Some(container) => found.id = container,
                None => {
                    return Err(StepError::Abort(format!(
                        "{} identical targets \"{text}\"; use phone_tap with coordinates",
                        found.matches
                    ))
                    .into());
                }
            }
        }
    }
    if !confirm {
        if is_irreversible(target) {
            return Err(StepError::NeedsConfirmation(target.to_owned()).into());
        }
        let label = match found.label {
            Some(label) => label,
            None => stale_or(wda.label(&found.id).await)?,
        };
        if is_irreversible(&label) {
            return Err(StepError::NeedsConfirmation(label).into());
        }
        if label.is_empty() {
            let name = match found.name {
                Some(name) => name,
                None => stale_or(wda.name(&found.id).await)?,
            };
            if is_irreversible(&name) {
                return Err(StepError::NeedsConfirmation(name).into());
            }
        }
    }
    match wda.click(&found.id).await {
        Ok(()) => Ok(()),
        Err(WdaError::StaleElement) => Err(TapError::Stale),
        Err(error) => Err(TapError::Step(outcome_unknown(step, error))),
    }
}

/// The label of a collapsed target, or its name when it has no label.
fn shown_text(found: &Target) -> String {
    match (&found.label, &found.name) {
        (Some(label), _) if !label.is_empty() => label.clone(),
        (_, Some(name)) => name.clone(),
        (Some(_) | None, None) => String::new(),
    }
}

/// Polls for `text` until it is on screen or `limit` has passed, returning `Find::None` then.
/// Ambiguity is returned at once rather than polled away.
async fn find_until<T: Transport>(
    wda: &Wda<T>,
    text: &str,
    limit: Duration,
) -> Result<Find, StepError> {
    let started = Instant::now();
    loop {
        match wda.find(text).await {
            Ok(Find::None) | Err(WdaError::StaleElement) => {}
            Err(error) => return Err(error.into()),
            Ok(found @ (Find::One(_) | Find::Ambiguous(_))) => return Ok(found),
        }
        let remaining = limit.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(Find::None);
        }
        sleep(POLL_INTERVAL.min(remaining)).await;
    }
}

async fn save_screenshot<T: Transport>(
    wda: &Wda<T>,
    recorder: &mut Recorder,
) -> Result<(), StepError> {
    let png = wda.screenshot_png().await?;
    tokio::fs::create_dir_all(&recorder.folder)
        .await
        .map_err(|error| StepError::Failed(format!("cannot create the run folder: {error}")))?;
    let path = recorder
        .folder
        .join(format!("{:02}.png", recorder.screenshots.len() + 1));
    tokio::fs::write(&path, png)
        .await
        .map_err(|error| StepError::Failed(format!("cannot write {}: {error}", path.display())))?;
    recorder.screenshots.push(path);
    Ok(())
}

fn describe(step: &Step) -> String {
    match step {
        Step::OpenUrl(url) => format!("open_url {url}"),
        Step::Launch(bundle_id) => format!("launch {bundle_id}"),
        Step::Terminate(bundle_id) => format!("terminate {bundle_id}"),
        Step::Tap { target, .. } => format!("tap \"{target}\""),
        // The text may be a secret, so only its length is recorded.
        Step::Type(text) => format!("type ({} characters)", text.chars().count()),
        Step::Key {
            key: Key::Return, ..
        } => "key return".to_owned(),
        Step::Key {
            key: Key::Delete, ..
        } => "key delete".to_owned(),
        Step::Home => "home".to_owned(),
        Step::Back => "back".to_owned(),
        Step::Swipe(direction) => format!("swipe {direction:?}").to_lowercase(),
        Step::WaitFor { text, .. } => format!("wait_for \"{text}\""),
        Step::Screenshot => "screenshot".to_owned(),
    }
}

fn way(step: &Step) -> &'static str {
    match step {
        Step::Tap { .. } | Step::WaitFor { .. } => "find",
        Step::OpenUrl(_)
        | Step::Launch(_)
        | Step::Terminate(_)
        | Step::Type(_)
        | Step::Key { .. }
        | Step::Home
        | Step::Back
        | Step::Swipe(_)
        | Step::Screenshot => "rule",
    }
}

/// Whether the step changes what is on screen, so the phone needs time to settle after it and an
/// interrupted run cannot tell whether it took effect.
fn acts(step: &Step) -> bool {
    match step {
        Step::WaitFor { .. } | Step::Screenshot => false,
        Step::OpenUrl(_)
        | Step::Launch(_)
        | Step::Terminate(_)
        | Step::Tap { .. }
        | Step::Type(_)
        | Step::Key { .. }
        | Step::Home
        | Step::Back
        | Step::Swipe(_) => true,
    }
}

/// How long the screen needs after `step` before it can be read. A back or swipe gesture keeps
/// animating after the finger lifts, and WDA stalls for seconds on a find made mid-transition.
fn settle_after(step: &Step, settle: Duration) -> Duration {
    match step {
        Step::Back | Step::Swipe(_) => settle.max(GESTURE_SETTLE),
        Step::OpenUrl(_)
        | Step::Launch(_)
        | Step::Terminate(_)
        | Step::Tap { .. }
        | Step::Type(_)
        | Step::Key { .. }
        | Step::Home
        | Step::WaitFor { .. }
        | Step::Screenshot => settle,
    }
}

/// Whether the step reads or touches the screen, so earlier actions must have settled first.
fn needs_still(step: &Step) -> bool {
    match step {
        Step::Tap { .. }
        | Step::Type(_)
        | Step::Key { .. }
        | Step::Swipe(_)
        | Step::Back
        | Step::Screenshot
        | Step::WaitFor { .. } => true,
        Step::OpenUrl(_) | Step::Launch(_) | Step::Terminate(_) | Step::Home => false,
    }
}

#[derive(Default)]
struct FinalCapture {
    jpeg: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    text: Option<String>,
}

async fn capture_final<T: Transport>(
    wda: &Wda<T>,
    req: &RunRequest,
    keep_png: bool,
) -> FinalCapture {
    let mut capture = FinalCapture::default();
    match wda.screenshot_png().await {
        Ok(png) => {
            match to_jpeg(&png) {
                Ok(jpeg) => capture.jpeg = Some(jpeg),
                Err(error) => log::warn!("cannot encode the final screenshot: {error}"),
            }
            if keep_png {
                capture.png = Some(png);
            }
        }
        Err(error) => log::warn!("cannot capture the final screenshot: {error}"),
    }
    if req.include_text {
        match wda.source_text().await {
            Ok(text) => capture.text = Some(text),
            Err(error) => log::warn!("cannot read the final screen text: {error}"),
        }
    }
    capture
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
