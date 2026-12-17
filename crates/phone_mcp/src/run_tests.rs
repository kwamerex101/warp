use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::{ImageFormat, RgbImage};
use reqwest::Method;
use serde_json::{Value, json};

use super::{RunRequest, RunResult, RunStatus, StepLog, run};
use crate::capture::slug;
use crate::guards::StuckReason;
use crate::steps::{Key, Step};
use crate::test_util::ScriptedTransport;
use crate::wda::{Transport, Wda, WdaError};

const SETTLE: Duration = Duration::from_millis(300);

fn element(id: &str) -> Value {
    json!({"ELEMENT": id, "element-6066-11e4-a52e-4f735466cecf": id})
}

fn ok(value: Value) -> Value {
    json!({ "value": value })
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    RgbImage::new(width, height)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .unwrap();
    bytes
}

fn screenshot_body(png: &[u8]) -> Value {
    ok(Value::String(STANDARD.encode(png)))
}

fn request(steps: Vec<Step>) -> RunRequest {
    RunRequest {
        goal: "test goal".to_owned(),
        steps,
        timeout: Duration::from_secs(120),
        include_text: false,
        full_screenshot: false,
    }
}

fn tap(target: &str) -> Step {
    Step::Tap {
        target: target.to_owned(),
        confirm: false,
    }
}

fn unlocked(transport: &ScriptedTransport) {
    transport.expect(Method::GET, "/wda/locked", 200, ok(json!(false)));
}

/// Scripts the `/status` call that joins session `s1` and the settings call that follows.
fn join(transport: &ScriptedTransport) {
    transport
        .expect(
            Method::GET,
            "/status",
            200,
            json!({"value": {"ready": true}, "sessionId": "s1"}),
        )
        .expect(
            Method::POST,
            "/session/s1/appium/settings",
            200,
            ok(Value::Null),
        );
}

fn find_one(transport: &ScriptedTransport, id: &str) {
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element(id)])),
    );
}

/// An element whose label is the searched text: one query, which settles the label too.
/// The other finds below script the queries that come back empty first.
fn find_one_by_name(transport: &ScriptedTransport, id: &str) {
    find_empty_queries(transport, 1);
    find_one(transport, id);
}

fn find_one_by_contains(transport: &ScriptedTransport, id: &str) {
    find_empty_queries(transport, 2);
    find_one(transport, id);
}

fn find_empty_queries(transport: &ScriptedTransport, count: usize) {
    for _ in 0..count {
        transport.expect(Method::POST, "/session/s1/elements", 200, ok(json!([])));
    }
}

fn find_nothing(transport: &ScriptedTransport) {
    for _ in 0..3 {
        transport.expect(Method::POST, "/session/s1/elements", 200, ok(json!([])));
    }
}

fn label_of(transport: &ScriptedTransport, id: &str, label: &str) {
    transport.expect(
        Method::GET,
        &format!("/session/s1/element/{id}/attribute/label"),
        200,
        ok(json!(label)),
    );
}

fn final_screenshot(transport: &ScriptedTransport) {
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&png(4, 4)));
}

async fn run_with(
    transport: ScriptedTransport,
    req: RunRequest,
    runs_dir: &Path,
) -> (RunResult, Wda<ScriptedTransport>) {
    let wda = Wda::new(transport);
    let result = run(&wda, req, SETTLE, runs_dir).await;
    (result, wda)
}

async fn run_simple(
    transport: ScriptedTransport,
    steps: Vec<Step>,
) -> (RunResult, Wda<ScriptedTransport>) {
    let dir = tempfile::tempdir().unwrap();
    run_with(transport, request(steps), dir.path()).await
}

fn logs_ok(logs: &[StepLog]) -> Vec<bool> {
    logs.iter().map(|log| log.ok).collect()
}

#[tokio::test(start_paused = true)]
async fn locked_phone_needs_setup_and_sends_nothing() {
    let transport = ScriptedTransport::new();
    transport.expect(Method::GET, "/wda/locked", 200, ok(json!(true)));

    let (result, wda) = run_simple(transport, vec![Step::Home]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsSetup("unlock the phone".to_owned())
    );
    assert!(result.steps.is_empty());
    assert!(result.final_jpeg.is_none());
    assert_eq!(wda.transport().request_lines(), ["GET /wda/locked"]);
}

#[tokio::test(start_paused = true)]
async fn runs_steps_in_order_and_reports_done() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/wda/apps/launch",
        200,
        ok(Value::Null),
    );
    find_one(&transport, "a");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    find_one(&transport, "b");
    final_screenshot(&transport);

    let steps = vec![
        Step::Launch("com.apple.Preferences".to_owned()),
        tap("General"),
        Step::WaitFor {
            text: "About".to_owned(),
            timeout: Duration::from_secs(10),
        },
    ];
    let (result, wda) = run_simple(transport, steps).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(logs_ok(&result.steps), [true, true, true]);
    let described: Vec<_> = result.steps.iter().map(|log| log.step.as_str()).collect();
    assert_eq!(
        described,
        [
            "launch com.apple.Preferences",
            "tap \"General\"",
            "wait_for \"About\""
        ]
    );
    let ways: Vec<_> = result.steps.iter().map(|log| log.way).collect();
    assert_eq!(ways, ["rule", "find", "find"]);
    assert_eq!(
        result.steps.iter().map(|log| log.index).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn tap_polls_until_the_element_appears() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_nothing(&transport);
    find_one(&transport, "a");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(result.status, RunStatus::Done);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn ambiguous_tap_fails_without_clicking() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_empty_queries(&transport, 2);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a"), element("b")])),
    );
    label_of(&transport, "a", "Row 1");
    label_of(&transport, "b", "Row 2");
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Row")]).await;

    assert_eq!(
        result.status,
        RunStatus::Failed("ambiguous target \"Row\": Row 1, Row 2".to_owned())
    );
    assert_eq!(result.steps.len(), 1);
    assert!(result.steps[0].detail.contains("Row 1, Row 2"));
    assert!(
        !wda.transport()
            .request_lines()
            .iter()
            .any(|line| line.ends_with("/click"))
    );
    wda.transport().assert_drained();
}

/// A phone where nothing is ever on screen: every element query comes back empty.
struct EmptyPhone;

#[async_trait]
impl Transport for EmptyPhone {
    async fn request(
        &self,
        method: Method,
        path: &str,
        _body: Option<Value>,
    ) -> Result<(u16, Value), WdaError> {
        let body = match (method.as_str(), path) {
            ("GET", "/wda/locked") => ok(json!(false)),
            ("GET", "/status") => json!({"value": {"ready": true}, "sessionId": "s1"}),
            ("GET", "/screenshot") => screenshot_body(&png(4, 4)),
            _ => ok(json!([])),
        };
        Ok((200, body))
    }
}

#[tokio::test(start_paused = true)]
async fn missing_tap_target_is_polled_for_five_seconds_per_attempt() {
    let wda = Wda::new(EmptyPhone);
    let dir = tempfile::tempdir().unwrap();
    let started = tokio::time::Instant::now();

    let result = run(&wda, request(vec![tap("Ghost")]), SETTLE, dir.path()).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert_eq!(logs_ok(&result.steps), [false, false]);
    assert!(result.steps[0].detail.contains("Ghost"));
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_secs(10), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(12), "{elapsed:?}");
}

#[tokio::test(start_paused = true)]
async fn wait_for_uses_its_own_timeout() {
    let wda = Wda::new(EmptyPhone);
    let dir = tempfile::tempdir().unwrap();
    let started = tokio::time::Instant::now();
    let steps = vec![Step::WaitFor {
        text: "About".to_owned(),
        timeout: Duration::from_secs(20),
    }];

    let result = run(&wda, request(steps), SETTLE, dir.path()).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert!(started.elapsed() >= Duration::from_secs(40));
}

#[tokio::test(start_paused = true)]
async fn irreversible_tap_without_confirm_stops_first() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one(&transport, "a");
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Send")]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsConfirmation("Send".to_owned())
    );
    assert!(result.final_png.is_some());
    assert!(
        !wda.transport()
            .request_lines()
            .iter()
            .any(|line| line.ends_with("/click"))
    );
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn harmless_target_with_irreversible_found_label_stops() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one_by_contains(&transport, "a");
    label_of(&transport, "a", "Pay now");
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Next")]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsConfirmation("Pay now".to_owned())
    );
    assert!(
        !wda.transport()
            .request_lines()
            .iter()
            .any(|line| line.ends_with("/click"))
    );
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn irreversible_tap_with_confirm_clicks() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one(&transport, "a");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);
    let step = Step::Tap {
        target: "Send".to_owned(),
        confirm: true,
    };

    let (result, wda) = run_simple(transport, vec![step]).await;

    assert_eq!(result.status, RunStatus::Done);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn step_failing_twice_is_stuck() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    for _ in 0..2 {
        find_one_by_name(&transport, "a");
        transport.expect(
            Method::GET,
            "/session/s1/element/a/attribute/label",
            500,
            json!({"value": {"error": "unknown error"}}),
        );
    }
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert_eq!(logs_ok(&result.steps), [false, false]);
    assert!(result.steps[0].detail.contains("500"));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn failure_before_acting_is_retried_and_can_succeed() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one_by_name(&transport, "a");
    transport.expect(
        Method::GET,
        "/session/s1/element/a/attribute/label",
        500,
        json!({"value": {"error": "unknown error"}}),
    );
    find_one_by_name(&transport, "a");
    label_of(&transport, "a", "General");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(logs_ok(&result.steps), [false, true]);
    assert_eq!(
        result.steps.iter().map(|log| log.index).collect::<Vec<_>>(),
        [1, 1]
    );
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn failed_type_is_not_retried() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/wda/keys",
        500,
        json!({"value": {"error": "unknown error"}}),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![Step::Type("12".to_owned())]).await;

    let RunStatus::Failed(message) = &result.status else {
        panic!("expected failed, got {:?}", result.status);
    };
    assert!(message.contains("outcome unknown"), "{message}");
    assert!(!message.contains("12"), "{message}");
    assert_eq!(result.steps.len(), 1);
    let keys = wda
        .transport()
        .request_lines()
        .iter()
        .filter(|line| line.ends_with("/wda/keys"))
        .count();
    assert_eq!(keys, 1);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn failed_confirmed_click_is_not_retried() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one(&transport, "a");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        500,
        json!({"value": {"error": "unknown error"}}),
    );
    final_screenshot(&transport);
    let step = Step::Tap {
        target: "Send".to_owned(),
        confirm: true,
    };

    let (result, wda) = run_simple(transport, vec![step]).await;

    let RunStatus::Failed(message) = &result.status else {
        panic!("expected failed, got {:?}", result.status);
    };
    assert!(
        message.starts_with("tap \"Send\": outcome unknown after"),
        "{message}"
    );
    let clicks = wda
        .transport()
        .request_lines()
        .iter()
        .filter(|line| line.ends_with("/click"))
        .count();
    assert_eq!(clicks, 1);
    wda.transport().assert_drained();
}

fn stale_click(transport: &ScriptedTransport) {
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        404,
        json!({"value": {"error": "stale element reference", "message": "gone"}}),
    );
}

fn click_count(wda: &Wda<ScriptedTransport>) -> usize {
    wda.transport()
        .request_lines()
        .iter()
        .filter(|line| line.ends_with("/click"))
        .count()
}

#[tokio::test(start_paused = true)]
async fn stale_click_finds_the_target_again() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one(&transport, "a");
    stale_click(&transport);
    find_one(&transport, "a");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(click_count(&wda), 2);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn click_that_stays_stale_fails_without_aborting() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    // The run loop repeats a failed step once before calling the run stuck.
    for _ in 0..6 {
        find_one(&transport, "a");
        stale_click(&transport);
    }
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    let details: Vec<_> = result.steps.iter().map(|log| log.detail.as_str()).collect();
    assert_eq!(
        details,
        ["\"General\" kept leaving the screen; it was not tapped"; 2]
    );
    assert_eq!(click_count(&wda), 6);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn stale_label_read_finds_the_target_again() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one_by_name(&transport, "a");
    transport.expect(
        Method::GET,
        "/session/s1/element/a/attribute/label",
        404,
        json!({"value": {"error": "stale element reference"}}),
    );
    find_one(&transport, "a");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(click_count(&wda), 1);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn wait_for_treats_a_stale_find_as_not_found_yet() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        404,
        json!({"value": {"error": "stale element reference"}}),
    );
    find_one(&transport, "a");
    final_screenshot(&transport);
    let step = Step::WaitFor {
        text: "About".to_owned(),
        timeout: Duration::from_secs(10),
    };

    let (result, wda) = run_simple(transport, vec![step]).await;

    assert_eq!(result.status, RunStatus::Done);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn empty_label_with_irreversible_name_stops() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one_by_name(&transport, "a");
    label_of(&transport, "a", "");
    transport.expect(
        Method::GET,
        "/session/s1/element/a/attribute/name",
        200,
        ok(json!("nextSendButton")),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Next")]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsConfirmation("nextSendButton".to_owned())
    );
    assert!(
        !wda.transport()
            .request_lines()
            .iter()
            .any(|line| line.ends_with("/click"))
    );
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn wait_for_with_several_matches_is_done() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_empty_queries(&transport, 2);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a"), element("b")])),
    );
    label_of(&transport, "a", "Row 1");
    label_of(&transport, "b", "Row 2");
    final_screenshot(&transport);
    let step = Step::WaitFor {
        text: "Row".to_owned(),
        timeout: Duration::from_secs(10),
    };

    let (result, wda) = run_simple(transport, vec![step]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(logs_ok(&result.steps), [true]);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn malformed_response_is_retried_once_then_stuck() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    for _ in 0..2 {
        transport.expect(Method::GET, "/screenshot", 200, ok(Value::Null));
    }
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![Step::Screenshot]).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert_eq!(result.steps.len(), 2);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn unreachable_wda_fails_fast_with_message() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    transport.expect_err(
        Method::GET,
        "/status",
        WdaError::Unreachable("connection refused".to_owned()),
    );
    transport.expect_err(
        Method::GET,
        "/screenshot",
        WdaError::Unreachable("connection refused".to_owned()),
    );

    let (result, wda) = run_simple(transport, vec![Step::Launch("com.x".to_owned())]).await;

    let RunStatus::Failed(message) = &result.status else {
        panic!("expected failed, got {:?}", result.status);
    };
    assert!(message.contains("WebDriverAgent"), "{message}");
    assert!(message.contains("connection refused"), "{message}");
    assert_eq!(result.steps.len(), 1);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn lost_session_fails_fast_without_retry() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    transport.expect_err(Method::GET, "/status", WdaError::SessionLost);
    transport.expect_err(Method::GET, "/screenshot", WdaError::SessionLost);

    let (result, wda) = run_simple(transport, vec![Step::Launch("com.x".to_owned())]).await;

    let RunStatus::Failed(message) = &result.status else {
        panic!("expected failed, got {:?}", result.status);
    };
    assert!(message.contains("WebDriverAgent"), "{message}");
    assert_eq!(result.steps.len(), 1);
    wda.transport().assert_drained();
}

/// Answers the lock check and the home button, then never answers anything again.
struct HangsAfterHome;

#[async_trait]
impl Transport for HangsAfterHome {
    async fn request(
        &self,
        method: Method,
        path: &str,
        _body: Option<Value>,
    ) -> Result<(u16, Value), WdaError> {
        match (method.as_str(), path) {
            ("GET", "/wda/locked") => Ok((200, ok(json!(false)))),
            ("POST", "/wda/homescreen") => Ok((200, ok(Value::Null))),
            _ => std::future::pending().await,
        }
    }
}

#[tokio::test(start_paused = true)]
async fn whole_run_times_out_and_keeps_the_log() {
    let wda = Wda::new(HangsAfterHome);
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(vec![Step::Home, Step::Launch("com.x".to_owned())]);
    req.timeout = Duration::from_millis(500);

    let result = run(&wda, req, SETTLE, dir.path()).await;

    let RunStatus::Failed(message) = &result.status else {
        panic!("expected failed, got {:?}", result.status);
    };
    assert!(message.starts_with("timed out after"), "{message}");
    assert_eq!(result.steps.len(), 2);
    assert_eq!(result.steps[0].step, "home");
    assert!(result.steps[0].ok);
    assert_eq!(result.steps[1].step, "launch com.x");
    assert!(!result.steps[1].ok);
    assert_eq!(result.steps[1].detail, "timed out; outcome unknown");
    assert!(result.final_jpeg.is_none());
}

#[tokio::test(start_paused = true)]
async fn timeout_during_a_find_step_is_only_timed_out() {
    let wda = Wda::new(HangsAfterHome);
    let dir = tempfile::tempdir().unwrap();
    let wait = Step::WaitFor {
        text: "About".to_owned(),
        timeout: Duration::from_secs(10),
    };
    let mut req = request(vec![Step::Home, wait]);
    req.timeout = Duration::from_millis(500);

    let result = run(&wda, req, SETTLE, dir.path()).await;

    assert_eq!(result.steps[1].detail, "timed out");
}

#[tokio::test(start_paused = true)]
async fn screenshot_steps_write_numbered_files() {
    let first = png(4, 4);
    let second = png(6, 6);
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&first));
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&second));
    final_screenshot(&transport);
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(vec![Step::Screenshot, Step::Screenshot]);
    req.goal = "Check Settings!".to_owned();

    let (result, wda) = run_with(transport, req, dir.path()).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(result.screenshots.len(), 2);
    let folder = result.screenshots[0].parent().unwrap();
    assert_eq!(folder.parent().unwrap(), dir.path());
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("check-settings-")
    );
    assert_eq!(result.screenshots[0].file_name().unwrap(), "01.png");
    assert_eq!(result.screenshots[1].file_name().unwrap(), "02.png");
    assert_eq!(std::fs::read(&result.screenshots[0]).unwrap(), first);
    assert_eq!(std::fs::read(&result.screenshots[1]).unwrap(), second);
    assert_eq!(result.steps[0].way, "rule");
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn failed_screenshot_step_is_a_step_failure() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    for _ in 0..2 {
        transport.expect(
            Method::GET,
            "/screenshot",
            500,
            json!({"value": {"error": "unknown error"}}),
        );
    }
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![Step::Screenshot]).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert!(result.screenshots.is_empty());
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn screenshot_write_failure_fails_the_step_with_the_io_message() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"a file, not a folder").unwrap();
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    for _ in 0..2 {
        transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&png(4, 4)));
    }
    final_screenshot(&transport);

    let (result, _wda) = run_with(transport, request(vec![Step::Screenshot]), &blocker).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert!(!result.steps[0].detail.is_empty());
}

fn decoded_size(jpeg: &[u8]) -> (u32, u32) {
    let image = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg).unwrap();
    (image.width(), image.height())
}

#[tokio::test(start_paused = true)]
async fn final_jpeg_is_downscaled_and_png_only_on_failure() {
    let big = png(2000, 4000);
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&big));

    let (done, _wda) = run_simple(transport, vec![]).await;

    assert_eq!(done.status, RunStatus::Done);
    assert_eq!(
        decoded_size(done.final_jpeg.as_deref().unwrap()),
        (512, 1024)
    );
    assert!(done.final_png.is_none());

    let transport = ScriptedTransport::new();
    unlocked(&transport);
    for _ in 0..2 {
        transport.expect(
            Method::GET,
            "/screenshot",
            500,
            json!({"value": {"error": "unknown error"}}),
        );
    }
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&big));
    let (failed, _wda) = run_simple(transport, vec![Step::Screenshot]).await;

    assert!(matches!(failed.status, RunStatus::Stuck(_)));
    assert_eq!(failed.final_png.as_deref().unwrap(), big.as_slice());
}

#[tokio::test(start_paused = true)]
async fn small_screens_are_not_upscaled_and_full_screenshot_keeps_the_png() {
    let small = png(300, 600);
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&small));
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(vec![]);
    req.full_screenshot = true;

    let (result, _wda) = run_with(transport, req, dir.path()).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(
        decoded_size(result.final_jpeg.as_deref().unwrap()),
        (300, 600)
    );
    assert_eq!(result.final_png.as_deref().unwrap(), small.as_slice());
}

#[tokio::test(start_paused = true)]
async fn failed_final_screenshot_keeps_the_status_and_drops_the_image() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    transport.expect(
        Method::GET,
        "/screenshot",
        500,
        json!({"value": {"error": "unknown error"}}),
    );

    let (result, wda) = run_simple(transport, vec![]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert!(result.final_jpeg.is_none());
    assert!(result.final_png.is_none());
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn text_only_when_asked() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![]).await;

    assert!(result.text.is_none());
    assert!(
        !wda.transport()
            .request_lines()
            .iter()
            .any(|line| line.contains("/source"))
    );

    let transport = ScriptedTransport::new();
    unlocked(&transport);
    final_screenshot(&transport);
    join(&transport);
    transport.expect(
        Method::GET,
        "/session/s1/source?format=json",
        200,
        ok(json!({"type": "StaticText", "label": "Hello", "isVisible": true})),
    );
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(vec![]);
    req.include_text = true;

    let (result, wda) = run_with(transport, req, dir.path()).await;

    assert_eq!(result.text.as_deref(), Some("Hello"));
    wda.transport().assert_drained();
}

/// Two elements whose label is the searched text, so no label is read.
fn two_found(transport: &ScriptedTransport) {
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a"), element("b")])),
    );
}

fn rect_of(transport: &ScriptedTransport, id: &str, x: f64, y: f64, width: f64, height: f64) {
    transport.expect(
        Method::GET,
        &format!("/session/s1/element/{id}/rect"),
        200,
        ok(json!({"x": x, "y": y, "width": width, "height": height})),
    );
}

/// Rects for `two_found` that sit side by side, so they are two controls.
fn side_by_side(transport: &ScriptedTransport) {
    rect_of(transport, "a", 20.0, 100.0, 150.0, 50.0);
    rect_of(transport, "b", 200.0, 100.0, 150.0, 50.0);
}

/// Rects for `two_found` where `a` is the text inside the button `b`.
fn button_with_text(transport: &ScriptedTransport) {
    rect_of(transport, "a", 36.0, 110.0, 100.0, 20.0);
    rect_of(transport, "b", 20.0, 100.0, 362.0, 50.0);
}

/// Two elements found by a partial match, so their labels are read.
fn two_found_by_contains(transport: &ScriptedTransport, label: &str) {
    find_empty_queries(transport, 2);
    two_found(transport);
    label_of(transport, "a", label);
    label_of(transport, "b", label);
}

fn no_clicks(wda: &Wda<ScriptedTransport>) -> bool {
    !wda.transport()
        .request_lines()
        .iter()
        .any(|line| line.ends_with("/click"))
}

#[tokio::test(start_paused = true)]
async fn confirmed_tap_on_identical_targets_fails_without_clicking() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    two_found(&transport);
    side_by_side(&transport);
    final_screenshot(&transport);
    let step = Step::Tap {
        target: "Send".to_owned(),
        confirm: true,
    };

    let (result, wda) = run_simple(transport, vec![step]).await;

    assert_eq!(
        result.status,
        RunStatus::Failed(
            "2 identical targets \"Send\"; use phone_tap with coordinates".to_owned()
        )
    );
    assert!(no_clicks(&wda));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn identical_targets_with_an_irreversible_label_fail_without_clicking() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    two_found_by_contains(&transport, "Pay now");
    side_by_side(&transport);
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Next")]).await;

    assert_eq!(
        result.status,
        RunStatus::Failed(
            "2 identical targets \"Pay now\"; use phone_tap with coordinates".to_owned()
        )
    );
    assert!(no_clicks(&wda));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn nested_matches_of_an_irreversible_target_need_confirmation() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    two_found(&transport);
    button_with_text(&transport);
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Send")]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsConfirmation("Send".to_owned())
    );
    assert!(no_clicks(&wda));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn confirmed_tap_on_nested_matches_clicks_the_container() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    two_found(&transport);
    button_with_text(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/element/b/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);
    let step = Step::Tap {
        target: "Send".to_owned(),
        confirm: true,
    };

    let (result, wda) = run_simple(transport, vec![step]).await;

    assert_eq!(result.status, RunStatus::Done);
    let clicks: Vec<_> = wda
        .transport()
        .request_lines()
        .into_iter()
        .filter(|line| line.ends_with("/click"))
        .collect();
    assert_eq!(clicks, vec!["POST /session/s1/element/b/click".to_owned()]);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn label_match_clicks_without_reading_the_label() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one(&transport, "a");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert!(
        wda.transport()
            .request_lines()
            .iter()
            .all(|line| !line.contains("/attribute/"))
    );
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn name_only_match_reads_the_label_before_clicking() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one_by_name(&transport, "a");
    label_of(&transport, "a", "Continue");
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("nextButton")]).await;

    assert_eq!(result.status, RunStatus::Done);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn name_only_match_with_an_irreversible_label_stops() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_one_by_name(&transport, "a");
    label_of(&transport, "a", "Pay now");
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("nextButton")]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsConfirmation("Pay now".to_owned())
    );
    assert!(no_clicks(&wda));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn collapsed_irreversible_label_matches_fail_without_clicking() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    two_found(&transport);
    side_by_side(&transport);
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Pay now")]).await;

    assert_eq!(
        result.status,
        RunStatus::Failed(
            "2 identical targets \"Pay now\"; use phone_tap with coordinates".to_owned()
        )
    );
    assert!(no_clicks(&wda));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn six_label_matches_are_ambiguous_without_clicking() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    let ids = ["a", "b", "c", "d", "e", "f"];
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(Value::Array(ids.iter().map(|id| element(id)).collect())),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("Row")]).await;

    assert_eq!(
        result.status,
        RunStatus::Failed("ambiguous target \"Row\": Row".to_owned())
    );
    assert!(no_clicks(&wda));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn harmless_identical_targets_click_the_first_without_rereading() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    two_found(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        200,
        ok(Value::Null),
    );
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![tap("General")]).await;

    assert_eq!(result.status, RunStatus::Done);
    wda.transport().assert_drained();
}

fn key_return(confirm: bool) -> Step {
    Step::Key {
        key: Key::Return,
        confirm,
    }
}

/// Scripts the keyboard query answering one return-key candidate per label, and their label reads.
fn keyboard_return(transport: &ScriptedTransport, labels: &[&str]) {
    let ids: Vec<String> = (0..labels.len()).map(|index| format!("k{index}")).collect();
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(Value::Array(ids.iter().map(|id| element(id)).collect())),
    );
    for (id, label) in ids.iter().zip(labels) {
        label_of(transport, id, label);
    }
}

fn keys_pressed(wda: &Wda<ScriptedTransport>) -> usize {
    wda.transport()
        .request_lines()
        .iter()
        .filter(|line| line.ends_with("/wda/keys"))
        .count()
}

#[tokio::test(start_paused = true)]
async fn return_key_labelled_send_needs_confirmation() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    keyboard_return(&transport, &["Send"]);
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![key_return(false)]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsConfirmation("Send".to_owned())
    );
    assert_eq!(keys_pressed(&wda), 0);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn plain_return_key_and_no_keyboard_are_pressed() {
    for labels in [&["return"][..], &[]] {
        let transport = ScriptedTransport::new();
        unlocked(&transport);
        join(&transport);
        keyboard_return(&transport, labels);
        transport.expect(Method::POST, "/session/s1/wda/keys", 200, ok(Value::Null));
        final_screenshot(&transport);

        let (result, wda) = run_simple(transport, vec![key_return(false)]).await;

        assert_eq!(result.status, RunStatus::Done, "{labels:?}");
        wda.transport().assert_drained();
    }
}

#[tokio::test(start_paused = true)]
async fn any_irreversible_return_key_candidate_needs_confirmation() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    keyboard_return(&transport, &["done", "send"]);
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![key_return(false)]).await;

    assert_eq!(
        result.status,
        RunStatus::NeedsConfirmation("send".to_owned())
    );
    assert_eq!(keys_pressed(&wda), 0);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn harmless_return_key_candidates_are_pressed() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    keyboard_return(&transport, &["done", "return"]);
    transport.expect(Method::POST, "/session/s1/wda/keys", 200, ok(Value::Null));
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![key_return(false)]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(keys_pressed(&wda), 1);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn confirmed_return_is_pressed_without_the_lookup() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    transport.expect(Method::POST, "/session/s1/wda/keys", 200, ok(Value::Null));
    final_screenshot(&transport);

    let (result, wda) = run_simple(transport, vec![key_return(true)]).await;

    assert_eq!(result.status, RunStatus::Done);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn settle_waits_only_before_steps_that_need_a_still_screen() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/wda/apps/launch",
        200,
        ok(Value::Null),
    );
    transport.expect(Method::POST, "/wda/homescreen", 200, ok(Value::Null));
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&png(4, 4)));
    final_screenshot(&transport);
    let started = tokio::time::Instant::now();

    let steps = vec![
        Step::Launch("com.x".to_owned()),
        Step::Home,
        Step::Screenshot,
    ];
    let (result, wda) = run_simple(transport, steps).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(started.elapsed(), SETTLE);
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn back_waits_for_the_transition_before_the_next_read() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    join(&transport);
    find_empty_queries(&transport, 1);
    transport
        .expect(
            Method::GET,
            "/session/s1/window/size",
            200,
            ok(json!({"width": 400, "height": 800})),
        )
        .expect(
            Method::POST,
            "/session/s1/wda/dragfromtoforduration",
            200,
            ok(Value::Null),
        );
    transport.expect(Method::GET, "/screenshot", 200, screenshot_body(&png(4, 4)));
    final_screenshot(&transport);
    let started = tokio::time::Instant::now();

    let (result, wda) = run_simple(transport, vec![Step::Back, Step::Screenshot]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(started.elapsed(), Duration::from_millis(450));
    wda.transport().assert_drained();
}

#[tokio::test(start_paused = true)]
async fn final_capture_waits_for_the_last_action_to_settle() {
    let transport = ScriptedTransport::new();
    unlocked(&transport);
    transport.expect(Method::POST, "/wda/homescreen", 200, ok(Value::Null));
    final_screenshot(&transport);
    let started = tokio::time::Instant::now();

    let (result, _wda) = run_simple(transport, vec![Step::Home]).await;

    assert_eq!(result.status, RunStatus::Done);
    assert_eq!(started.elapsed(), SETTLE);
    assert_eq!(result.total_ms, 300);
    assert!(result.capture_ms <= result.total_ms);
}

#[tokio::test(start_paused = true)]
async fn wait_for_after_an_action_waits_for_the_settle_deadline() {
    let wda = Wda::new(EmptyPhone);
    let dir = tempfile::tempdir().unwrap();
    let started = tokio::time::Instant::now();
    let steps = vec![
        Step::Home,
        Step::WaitFor {
            text: "About".to_owned(),
            timeout: Duration::from_secs(1),
        },
    ];

    let result = run(&wda, request(steps), SETTLE, dir.path()).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert_eq!(started.elapsed(), SETTLE + Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn failed_steps_do_not_settle() {
    let wda = Wda::new(EmptyPhone);
    let dir = tempfile::tempdir().unwrap();
    let started = tokio::time::Instant::now();
    let steps = vec![Step::WaitFor {
        text: "About".to_owned(),
        timeout: Duration::from_secs(1),
    }];

    let result = run(&wda, request(steps), SETTLE, dir.path()).await;

    assert_eq!(
        result.status,
        RunStatus::Stuck(StuckReason::SameStepFailedTwice)
    );
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[test]
fn run_status_serializes_with_a_reason_except_for_done() {
    let cases = [
        (RunStatus::Done, json!({"status": "done"})),
        (
            RunStatus::Stuck(StuckReason::SameStepFailedTwice),
            json!({"status": "stuck", "reason": "the same step failed twice"}),
        ),
        (
            RunStatus::Failed("boom".to_owned()),
            json!({"status": "failed", "reason": "boom"}),
        ),
        (
            RunStatus::NeedsSetup("unlock the phone".to_owned()),
            json!({"status": "needs_setup", "reason": "unlock the phone"}),
        ),
        (
            RunStatus::NeedsConfirmation("Send".to_owned()),
            json!({"status": "needs_confirmation", "reason": "Send"}),
        ),
    ];
    for (status, expected) in cases {
        assert_eq!(serde_json::to_value(&status).unwrap(), expected);
        assert_eq!(status.as_str(), expected["status"].as_str().unwrap());
        assert_eq!(status.reason().as_deref(), expected["reason"].as_str());
    }
}

#[test]
fn slugs_are_lowercase_dashed_and_capped() {
    assert_eq!(slug("Check Settings!"), "check-settings");
    assert_eq!(slug("  --  "), "run");
    assert_eq!(slug(""), "run");
    let long = slug(&"abc def ".repeat(20));
    assert!(long.len() <= 40, "{long}");
    assert!(!long.ends_with('-'), "{long}");
}
