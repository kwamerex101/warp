use std::net::TcpListener as StdTcpListener;
use std::sync::Mutex as StdMutex;

use async_tungstenite::tokio::accept_async;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use rmcp::{ServiceError, ServiceExt};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::*;

struct Harness {
    client: RunningService<RoleClient, ()>,
    dir: tempfile::TempDir,
}

const FAST: Timing = Timing {
    open_command: Duration::from_secs(5),
    poll: Duration::from_millis(5),
    navigation: Duration::from_millis(100),
    ready: Duration::from_millis(100),
    after_input: Duration::ZERO,
};

async fn connect(cdp_port: u16, open_program: &str) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let mut server = PanelsMcpServer::new(PanelsMcpConfig {
        notes_path: dir.path().join("scratchpad.md"),
        cdp_port,
        url_scheme: "lazyterminal".to_owned(),
        app_bundle: None,
    });
    server.open_program = Path::new(open_program).into();
    server.timing = FAST;
    let (client_stream, server_stream) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let running = server.serve(server_stream).await.unwrap();
        running.waiting().await.unwrap();
    });
    Harness {
        client: ().serve(client_stream).await.unwrap(),
        dir,
    }
}

fn unused_port() -> u16 {
    StdTcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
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

fn failed(result: &CallToolResult) -> bool {
    result.is_error == Some(true)
}

/// Every CDP command the fake browser received, as `(method, params)`.
type Commands = Arc<StdMutex<Vec<(String, Value)>>>;

/// A browser with one page, answering `/json/list` and the CDP commands the tools send.
async fn fake_browser() -> (u16, Commands) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Commands::default();
    let log = commands.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve_connection(stream, port, log.clone()));
        }
    });
    (port, commands)
}

async fn serve_connection(mut stream: TcpStream, port: u16, commands: Commands) {
    let mut head = [0; 64];
    let read = stream.peek(&mut head).await.unwrap();
    if head[..read].starts_with(b"GET /json/list") {
        let mut request = [0; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let body = json!([{
            "type": "page",
            "title": "Fake",
            "url": "http://localhost:3000/",
            "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/page/1"),
        }])
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        return;
    }
    let mut socket = accept_async(stream).await.unwrap();
    while let Some(Ok(message)) = futures::StreamExt::next(&mut socket).await {
        let Ok(request) = message.to_text() else {
            continue;
        };
        let Ok(request) = serde_json::from_str::<Value>(request) else {
            continue;
        };
        let method = request["method"].as_str().unwrap().to_owned();
        let params = request["params"].clone();
        let result = match method.as_str() {
            "Runtime.evaluate" => {
                let expression = params["expression"].as_str().unwrap();
                let ready_checks = commands
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, params)| params["expression"] == READY_STATE)
                    .count();
                // The listed URL runs ahead of the document, which is still blank at first.
                let is_blank = ready_checks < 2;
                let value = if expression == READY_STATE {
                    let url = if is_blank {
                        "about:blank"
                    } else {
                        "http://localhost:3000/"
                    };
                    json!({ "ready": "complete", "url": url })
                } else if expression == TITLE_AND_URL && ready_checks == 1 {
                    json!({ "title": "", "url": "about:blank" })
                } else if expression == TITLE_AND_URL {
                    json!({ "title": "Fake", "url": "http://localhost:3000/" })
                } else if expression.contains("scrollIntoView") {
                    json!({ "x": 10.0, "y": 20.0 })
                } else {
                    json!({ "title": "Fake", "elements": [] })
                };
                json!({ "result": { "value": value } })
            }
            "Page.captureScreenshot" => json!({ "data": "anBlZw==" }),
            _ => json!({}),
        };
        commands.lock().unwrap().push((method, params));
        let event = json!({ "method": "Page.someEvent", "params": {} }).to_string();
        let reply = json!({ "id": request["id"], "result": result }).to_string();
        for text in [event, reply] {
            futures::SinkExt::send(
                &mut socket,
                async_tungstenite::tungstenite::Message::text(text),
            )
            .await
            .unwrap();
        }
    }
}

#[tokio::test]
async fn lists_the_tools_and_instructions() {
    let harness = connect(unused_port(), "/usr/bin/true").await;
    let mut tools: Vec<(String, bool)> = harness
        .client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| {
            let read_only = tool
                .annotations
                .and_then(|annotations| annotations.read_only_hint)
                .unwrap_or(false);
            (tool.name.to_string(), read_only)
        })
        .collect();
    tools.sort();
    let expected = [
        ("browser_click", false),
        ("browser_open", false),
        ("browser_read", true),
        ("browser_screenshot", true),
        ("browser_type", false),
        ("notes_append", false),
        ("notes_edit", false),
        ("notes_read", true),
    ];
    assert_eq!(
        tools,
        expected.map(|(name, read_only)| (name.to_owned(), read_only))
    );

    let info = harness.client.peer_info().expect("server info");
    assert_eq!(info.server_info.clone().unwrap().name, SERVER_NAME);
    assert_eq!(info.instructions.as_deref(), Some(INSTRUCTIONS));
}

#[tokio::test]
async fn notes_tools_work_on_the_file() {
    let harness = connect(unused_port(), "/usr/bin/true").await;
    let client = &harness.client;
    let empty = call(client, "notes_read", json!({})).await.unwrap();
    assert_eq!(text(&empty), "The notes are empty.");

    let blank = call(client, "notes_append", json!({"text": " \n"}))
        .await
        .unwrap();
    assert!(failed(&blank));

    for line in ["buy milk", "call home"] {
        let added = call(client, "notes_append", json!({ "text": line }))
            .await
            .unwrap();
        assert!(!failed(&added));
    }
    let edited = call(
        client,
        "notes_edit",
        json!({"old_text": "milk", "new_text": "oat milk"}),
    )
    .await
    .unwrap();
    assert!(!failed(&edited));
    let missing = call(
        client,
        "notes_edit",
        json!({"old_text": "bread", "new_text": ""}),
    )
    .await
    .unwrap();
    assert!(failed(&missing));
    assert!(text(&missing).contains("notes_read"));

    let read = call(client, "notes_read", json!({})).await.unwrap();
    assert_eq!(text(&read), "buy oat milk\ncall home\n");
    assert_eq!(
        std::fs::read_to_string(harness.dir.path().join("scratchpad.md")).unwrap(),
        "buy oat milk\ncall home\n"
    );
}

#[tokio::test]
async fn browser_tools_say_when_the_panel_is_not_running() {
    let harness = connect(unused_port(), "/usr/bin/true").await;
    for (tool, arguments) in [
        ("browser_read", json!({})),
        ("browser_click", json!({"ref": 1})),
        ("browser_type", json!({"text": "hi"})),
        ("browser_screenshot", json!({})),
    ] {
        let result = call(&harness.client, tool, arguments).await.unwrap();
        assert!(failed(&result), "{tool}");
        assert_eq!(
            text(&result),
            "The Browser panel isn't running. Call browser_open first."
        );
    }
    let opened = call(
        &harness.client,
        "browser_open",
        json!({"url": "localhost:3000"}),
    )
    .await
    .unwrap();
    assert!(failed(&opened));
    assert!(text(&opened).contains("did not start"));
}

#[tokio::test]
async fn browser_tools_reject_bad_arguments() {
    let harness = connect(unused_port(), "/usr/bin/true").await;
    for (tool, arguments) in [
        ("browser_open", json!({"url": "file:///etc/passwd"})),
        ("browser_click", json!({})),
        ("browser_click", json!({"ref": 1, "text": "Go"})),
        (
            "browser_type",
            json!({"text": "a", "ref": 1, "selector": "input"}),
        ),
    ] {
        let result = call(&harness.client, tool, arguments).await.unwrap();
        assert!(failed(&result), "{tool}");
        assert!(!text(&result).contains("isn't running"), "{tool}");
    }
}

#[tokio::test]
async fn browser_open_reports_a_failed_launch() {
    let harness = connect(unused_port(), "/usr/bin/false").await;
    let result = call(
        &harness.client,
        "browser_open",
        json!({"url": "localhost:3000"}),
    )
    .await
    .unwrap();
    assert!(failed(&result));
    assert!(text(&result).contains("could not be asked"));
}

#[tokio::test]
async fn browser_tools_drive_the_page_over_cdp() {
    let (port, commands) = fake_browser().await;
    let harness = connect(port, "/usr/bin/true").await;
    let client = &harness.client;

    let opened = call(client, "browser_open", json!({"url": "localhost:3000"}))
        .await
        .unwrap();
    assert_eq!(text(&opened), "Title: Fake\nURL: http://localhost:3000/");

    let read = call(client, "browser_read", json!({})).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(text(&read)).unwrap()["title"],
        "Fake"
    );

    commands.lock().unwrap().clear();
    let clicked = call(client, "browser_click", json!({"text": "Go"}))
        .await
        .unwrap();
    assert!(text(&clicked).starts_with("Clicked."));
    let events: Vec<_> = commands
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "Input.dispatchMouseEvent")
        .map(|(_, params)| params["type"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(events, ["mouseMoved", "mousePressed", "mouseReleased"]);

    commands.lock().unwrap().clear();
    let typed = call(
        client,
        "browser_type",
        json!({"text": "hello", "submit": true}),
    )
    .await
    .unwrap();
    assert!(!failed(&typed), "{}", text(&typed));
    let input: Vec<_> = commands
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method.starts_with("Input."))
        .map(|(method, params)| (method.clone(), params["text"].clone()))
        .collect();
    assert_eq!(
        input,
        [
            ("Input.insertText".to_owned(), json!("hello")),
            ("Input.dispatchKeyEvent".to_owned(), json!("\r")),
            ("Input.dispatchKeyEvent".to_owned(), Value::Null),
        ]
    );

    let shot = call(client, "browser_screenshot", json!({})).await.unwrap();
    assert_eq!(shot.content[0].as_image().expect("image").data, "anBlZw==");
}
