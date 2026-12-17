use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use image::{ImageFormat, RgbImage};
use reqwest::Method;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use rmcp::{ServiceError, ServiceExt};
use serde_json::{Value, json};

use super::*;
use crate::test_util::ScriptedTransport;
use crate::wda::WdaError;

struct Harness {
    client: RunningService<RoleClient, ()>,
    transport: Arc<ScriptedTransport>,
    runs_dir: tempfile::TempDir,
}

async fn connect() -> Harness {
    let transport = Arc::new(ScriptedTransport::new());
    let runs_dir = tempfile::tempdir().unwrap();
    let config = PhoneMcpConfig {
        wda_url: "http://127.0.0.1:8101".to_owned(),
        settle: Duration::ZERO,
        runs_dir: runs_dir.path().to_owned(),
    };
    let (client_stream, server_stream) = tokio::io::duplex(1 << 20);
    let server = PhoneMcpServer::with_transport(config, transport.clone());
    tokio::spawn(async move {
        let running = server.serve(server_stream).await.unwrap();
        running.waiting().await.unwrap();
    });
    Harness {
        client: ().serve(client_stream).await.unwrap(),
        transport,
        runs_dir,
    }
}

async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    arguments: Value,
) -> Result<CallToolResult, ServiceError> {
    let Value::Object(arguments) = arguments else {
        panic!("tool arguments must be an object");
    };
    client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
}

fn text(result: &CallToolResult) -> &str {
    &result.content[0].as_text().expect("text content").text
}

fn ok(value: Value) -> Value {
    json!({ "value": value })
}

fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    RgbImage::new(4, 4)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .unwrap();
    bytes
}

fn screenshot_body() -> Value {
    ok(Value::String(STANDARD.encode(png())))
}

fn unlocked(transport: &ScriptedTransport) {
    transport.expect(Method::GET, "/wda/locked", 200, ok(json!(false)));
}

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

fn element(id: &str) -> Value {
    json!({"ELEMENT": id, "element-6066-11e4-a52e-4f735466cecf": id})
}

#[tokio::test]
async fn lists_all_tools_with_contract_names() {
    let harness = connect().await;
    let tools: serde_json::Map<String, Value> = harness
        .client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| {
            let names = |key: &str| {
                let mut names: Vec<String> = match tool.input_schema.get(key) {
                    Some(Value::Object(properties)) => properties.keys().cloned().collect(),
                    Some(Value::Array(required)) => required
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    _ => Vec::new(),
                };
                names.sort();
                names
            };
            (
                tool.name.to_string(),
                json!({ "arguments": names("properties"), "required": names("required") }),
            )
        })
        .collect();
    let server = harness
        .client
        .peer_info()
        .and_then(|info| info.server_info.clone())
        .expect("server info")
        .name;
    let contract: Value = serde_json::from_str(include_str!("../tool_contract.json")).unwrap();
    assert_eq!(json!({ "server": server, "tools": tools }), contract);
}

#[tokio::test]
async fn phone_run_returns_json_and_jpeg() {
    let harness = connect().await;
    unlocked(&harness.transport);
    harness
        .transport
        .expect(Method::POST, "/wda/homescreen", 200, ok(Value::Null))
        .expect(Method::GET, "/screenshot", 200, screenshot_body());

    let result = call(
        &harness.client,
        "phone_run",
        json!({"goal": "go home", "steps": [{"home": true}]}),
    )
    .await
    .unwrap();

    assert_eq!(result.is_error, Some(false));
    let report: Value = serde_json::from_str(text(&result)).unwrap();
    assert_eq!(report["status"], "done");
    assert!(report.get("reason").is_none());
    assert_eq!(report["steps"][0]["step"], "home");
    assert_eq!(report["steps"][0]["ok"], true);
    assert_eq!(report["screenshots"], json!([]));
    assert!(report.get("text").is_none());
    assert!(report["total_ms"].is_u64(), "{report}");
    assert!(report["capture_ms"].is_u64(), "{report}");
    assert_eq!(result.content.len(), 2);
    let image = result.content[1].as_image().expect("jpeg content");
    assert_eq!(image.mime_type, "image/jpeg");
    assert_eq!(&STANDARD.decode(&image.data).unwrap()[..2], [0xFF, 0xD8]);
    harness.transport.assert_drained();
}

#[tokio::test]
async fn phone_run_failure_adds_the_png_and_lists_saved_screenshots() {
    let harness = connect().await;
    unlocked(&harness.transport);
    harness
        .transport
        .expect(Method::GET, "/screenshot", 200, screenshot_body());
    join(&harness.transport);
    harness
        .transport
        .expect(Method::POST, "/session/s1/elements", 200, ok(json!([])))
        .expect(Method::POST, "/session/s1/elements", 200, ok(json!([])))
        .expect(
            Method::POST,
            "/session/s1/elements",
            200,
            ok(json!([element("a"), element("b")])),
        )
        .expect(
            Method::GET,
            "/session/s1/element/a/attribute/label",
            200,
            ok(json!("Delete photo")),
        )
        .expect(
            Method::GET,
            "/session/s1/element/b/attribute/label",
            200,
            ok(json!("Delete note")),
        )
        .expect(Method::GET, "/screenshot", 200, screenshot_body());

    let result = call(
        &harness.client,
        "phone_run",
        json!({"goal": "delete", "steps": [{"screenshot": true}, {"tap": "Delete"}]}),
    )
    .await
    .unwrap();

    let report: Value = serde_json::from_str(text(&result)).unwrap();
    assert_eq!(report["status"], "failed");
    assert!(report["reason"].as_str().unwrap().contains("ambiguous"));
    let screenshots = report["screenshots"].as_array().unwrap();
    assert_eq!(screenshots.len(), 1);
    let saved = std::path::Path::new(screenshots[0].as_str().unwrap());
    assert!(saved.starts_with(harness.runs_dir.path()));
    assert!(saved.ends_with("01.png"));
    assert!(saved.exists());
    let mime_types: Vec<_> = result
        .content
        .iter()
        .skip(1)
        .map(|block| block.as_image().expect("image content").mime_type.clone())
        .collect();
    assert_eq!(mime_types, ["image/jpeg", "image/png"]);
    harness.transport.assert_drained();
}

#[tokio::test]
async fn phone_run_bad_steps_is_tool_error() {
    let harness = connect().await;
    let result = call(
        &harness.client,
        "phone_run",
        json!({"goal": "bad", "steps": [{"home": true}, {"launch": 5}]}),
    )
    .await
    .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(text(&result).contains("step 2"), "{}", text(&result));
    assert!(harness.transport.requests().is_empty());
}

#[tokio::test]
async fn phone_run_zero_limits_are_tool_errors() {
    let harness = connect().await;
    for arguments in [
        json!({"goal": "g", "steps": [{"home": true}], "max_steps": 0}),
        json!({"goal": "g", "steps": [{"home": true}], "timeout_s": 0}),
    ] {
        let result = call(&harness.client, "phone_run", arguments).await.unwrap();
        assert_eq!(result.is_error, Some(true));
    }
    assert!(harness.transport.requests().is_empty());
}

#[tokio::test]
async fn phone_run_with_too_many_steps_is_a_tool_error_before_touching_the_phone() {
    let harness = connect().await;
    let result = call(
        &harness.client,
        "phone_run",
        json!({"goal": "g", "steps": [{"home": true}, {"home": true}, {"home": true}], "max_steps": 2}),
    )
    .await
    .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(text(&result), "too many steps: 3 > 2");
    assert!(harness.transport.requests().is_empty());
}

#[tokio::test]
async fn phone_status_reports_unreachable_without_error_result() {
    let harness = connect().await;
    harness.transport.expect_err(
        Method::GET,
        "/status",
        WdaError::Unreachable("connection refused".to_owned()),
    );
    let result = call(&harness.client, "phone_status", json!({}))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(false));
    let status: Value = serde_json::from_str(text(&result)).unwrap();
    assert_eq!(status["wda_url"], "http://127.0.0.1:8101");
    assert_eq!(status["reachable"], false);
    assert_eq!(status["ready"], false);
    assert_eq!(status["session_id"], Value::Null);
    assert_eq!(status["locked"], Value::Null);
    assert!(
        status["error"]
            .as_str()
            .unwrap()
            .contains("connection refused")
    );
}

#[tokio::test]
async fn phone_status_reports_a_reachable_phone() {
    let harness = connect().await;
    harness
        .transport
        .expect(
            Method::GET,
            "/status",
            200,
            json!({"value": {"ready": true}, "sessionId": "s1"}),
        )
        .expect(Method::GET, "/wda/locked", 200, ok(json!(true)));
    let result = call(&harness.client, "phone_status", json!({}))
        .await
        .unwrap();
    let status: Value = serde_json::from_str(text(&result)).unwrap();
    assert_eq!(status["reachable"], true);
    assert_eq!(status["ready"], true);
    assert_eq!(status["session_id"], "s1");
    assert_eq!(status["locked"], true);
    assert!(status.get("error").is_none());
}

#[tokio::test]
async fn phone_find_reports_ambiguous_labels() {
    let harness = connect().await;
    join(&harness.transport);
    harness
        .transport
        .expect(Method::POST, "/session/s1/elements", 200, ok(json!([])))
        .expect(Method::POST, "/session/s1/elements", 200, ok(json!([])))
        .expect(
            Method::POST,
            "/session/s1/elements",
            200,
            ok(json!([element("a"), element("b")])),
        )
        .expect(
            Method::GET,
            "/session/s1/element/a/attribute/label",
            200,
            ok(json!("Delete photo")),
        )
        .expect(
            Method::GET,
            "/session/s1/element/b/attribute/label",
            200,
            ok(json!("Delete note")),
        );
    let result = call(&harness.client, "phone_find", json!({"text": "Delete"}))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(false));
    assert_eq!(text(&result), "ambiguous: Delete photo, Delete note");
}

#[tokio::test]
async fn phone_find_reports_found_and_not_found() {
    let harness = connect().await;
    join(&harness.transport);
    harness.transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a")])),
    );
    let found = call(&harness.client, "phone_find", json!({"text": "Settings"}))
        .await
        .unwrap();
    assert_eq!(text(&found), "found");

    for _ in 0..3 {
        harness
            .transport
            .expect(Method::POST, "/session/s1/elements", 200, ok(json!([])));
    }
    let missing = call(&harness.client, "phone_find", json!({"text": "Nope"}))
        .await
        .unwrap();
    assert_eq!(text(&missing), "not found");
}

#[tokio::test]
async fn phone_screenshot_returns_a_jpeg() {
    let harness = connect().await;
    harness
        .transport
        .expect(Method::GET, "/screenshot", 200, screenshot_body());
    let result = call(&harness.client, "phone_screenshot", json!({}))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(false));
    let image = result.content[0].as_image().expect("jpeg content");
    assert_eq!(image.mime_type, "image/jpeg");
}

#[tokio::test]
async fn single_action_tools_answer_ok() {
    let harness = connect().await;
    join(&harness.transport);
    harness
        .transport
        .expect(Method::POST, "/session/s1/actions", 200, ok(Value::Null))
        .expect(Method::POST, "/session/s1/wda/keys", 200, ok(Value::Null))
        .expect(Method::POST, "/wda/homescreen", 200, ok(Value::Null))
        .expect(Method::POST, "/session/s1/url", 200, ok(Value::Null));
    for (tool, arguments) in [
        ("phone_tap", json!({"x": 10, "y": 20.5})),
        ("phone_type", json!({"text": "hi"})),
        ("phone_home", json!({})),
        ("phone_open_url", json!({"url": "https://example.com"})),
    ] {
        let result = call(&harness.client, tool, arguments).await.unwrap();
        assert_eq!(result.is_error, Some(false), "{tool}");
        assert_eq!(text(&result), "ok", "{tool}");
    }
    harness.transport.assert_drained();
}

#[tokio::test]
async fn wda_http_errors_are_truncated_tool_errors() {
    let harness = connect().await;
    join(&harness.transport);
    harness.transport.expect(
        Method::POST,
        "/session/s1/url",
        500,
        json!({"value": {"message": "x".repeat(2000)}}),
    );
    let result = call(&harness.client, "phone_open_url", json!({"url": "u"}))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(text(&result).contains("HTTP 500"));
    assert!(text(&result).chars().count() < 400, "{}", text(&result));
    assert!(text(&result).ends_with('…'));
}

#[tokio::test]
async fn phone_run_bounds_long_wda_error_bodies() {
    let harness = connect().await;
    unlocked(&harness.transport);
    harness.transport.expect(
        Method::POST,
        "/wda/homescreen",
        500,
        json!({"value": {"message": "x".repeat(2000)}}),
    );
    harness
        .transport
        .expect(Method::GET, "/screenshot", 200, screenshot_body());

    let result = call(
        &harness.client,
        "phone_run",
        json!({"goal": "home", "steps": [{"home": true}]}),
    )
    .await
    .unwrap();

    let report: Value = serde_json::from_str(text(&result)).unwrap();
    assert_eq!(report["status"], "failed");
    assert!(report["reason"].as_str().unwrap().chars().count() < 500);
    assert!(
        report["steps"][0]["detail"]
            .as_str()
            .unwrap()
            .chars()
            .count()
            < 500
    );
}
