use reqwest::Method;
use serde_json::{Value, json};

use crate::test_util::ScriptedTransport;
use crate::wda::{Find, HttpTransport, Target, Wda, WdaError};

fn element(id: &str) -> Value {
    json!({"ELEMENT": id, "element-6066-11e4-a52e-4f735466cecf": id})
}

fn ok(value: Value) -> Value {
    json!({ "value": value })
}

fn one(id: &str) -> Find {
    Find::One(Target::single(id))
}

fn labelled(id: &str, label: &str) -> Find {
    Find::One(Target {
        label: Some(label.to_owned()),
        ..Target::single(id)
    })
}

fn invalid_session() -> Value {
    json!({"value": {"error": "invalid session id", "message": "gone"}})
}

fn status_with_session(id: &str) -> Value {
    json!({"value": {"ready": true}, "sessionId": id})
}

fn settings_body() -> Value {
    json!({"settings": {"waitForIdleTimeout": 0, "animationCoolOffTimeout": 0}})
}

/// Scripts the `/status` call that joins session `s1` and the settings call that follows.
fn join_s1(transport: &ScriptedTransport) {
    transport
        .expect(Method::GET, "/status", 200, status_with_session("s1"))
        .expect(
            Method::POST,
            "/session/s1/appium/settings",
            200,
            ok(Value::Null),
        );
}

#[tokio::test]
async fn joins_active_session_before_creating_one() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a")])),
    );
    let wda = Wda::new(transport);

    assert_eq!(wda.find("General").await.unwrap(), labelled("a", "General"));

    let lines = wda.transport().request_lines();
    assert!(!lines.contains(&"POST /session".to_owned()));
    assert_eq!(lines.last().unwrap(), "POST /session/s1/elements");
    wda.transport().assert_drained();
}

#[tokio::test]
async fn creates_a_session_when_none_is_active() {
    let transport = ScriptedTransport::new();
    transport
        .expect(
            Method::GET,
            "/status",
            200,
            json!({"value": {"ready": true}, "sessionId": null}),
        )
        .expect(
            Method::POST,
            "/session",
            200,
            json!({"value": {"sessionId": "n1"}, "sessionId": "n1"}),
        )
        .expect(
            Method::POST,
            "/session/n1/appium/settings",
            200,
            ok(Value::Null),
        )
        .expect(
            Method::POST,
            "/session/n1/elements",
            200,
            ok(json!([element("a")])),
        );
    let wda = Wda::new(transport);

    wda.find("General").await.unwrap();

    let requests = wda.transport().requests();
    assert_eq!(
        requests[1].body,
        Some(json!({"capabilities": {"alwaysMatch": {}}}))
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn applies_idle_settings_once_per_session() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport
        .expect(
            Method::POST,
            "/session/s1/elements",
            200,
            ok(json!([element("a")])),
        )
        .expect(
            Method::POST,
            "/session/s1/elements",
            200,
            ok(json!([element("b")])),
        );
    let wda = Wda::new(transport);

    wda.find("One").await.unwrap();
    wda.find("Two").await.unwrap();

    let settings: Vec<_> = wda
        .transport()
        .requests()
        .into_iter()
        .filter(|r| r.path == "/session/s1/appium/settings")
        .collect();
    assert_eq!(settings.len(), 1);
    assert_eq!(settings[0].body, Some(settings_body()));
    wda.transport().assert_drained();
}

#[tokio::test]
async fn recreates_session_once_on_invalid_session_id() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport
        .expect(Method::POST, "/session/s1/elements", 404, invalid_session())
        .expect(
            Method::POST,
            "/session",
            200,
            json!({"value": {"sessionId": "s2"}, "sessionId": "s2"}),
        )
        .expect(
            Method::POST,
            "/session/s2/appium/settings",
            200,
            ok(Value::Null),
        )
        .expect(
            Method::POST,
            "/session/s2/elements",
            200,
            ok(json!([element("a")])),
        );
    let wda = Wda::new(transport);

    assert_eq!(wda.find("General").await.unwrap(), labelled("a", "General"));
    wda.transport().assert_drained();
}

#[tokio::test]
async fn second_invalid_session_id_is_session_lost() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport
        .expect(Method::POST, "/session/s1/elements", 404, invalid_session())
        .expect(
            Method::POST,
            "/session",
            200,
            json!({"value": {"sessionId": "s2"}, "sessionId": "s2"}),
        )
        .expect(
            Method::POST,
            "/session/s2/appium/settings",
            200,
            ok(Value::Null),
        )
        .expect(Method::POST, "/session/s2/elements", 404, invalid_session());
    let wda = Wda::new(transport);

    assert!(matches!(
        wda.find("General").await,
        Err(WdaError::SessionLost)
    ));
    wda.transport().assert_drained();
}

#[tokio::test]
async fn label_match_is_one_query_and_reads_no_label() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a")])),
    );
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("General").await.unwrap(),
        Find::One(Target {
            id: "a".into(),
            ids: vec!["a".into()],
            matches: 1,
            label: Some("General".into()),
            name: None,
        })
    );

    let requests = wda.transport().requests();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.path.ends_with("/elements"))
            .count(),
        1
    );
    assert!(requests.iter().all(|r| !r.path.contains("/attribute/")));
    assert_eq!(
        requests.last().unwrap().body,
        Some(json!({
            "using": "predicate string",
            "value": "label == 'General'"
        }))
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn several_label_matches_collapse_without_reading_labels() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a"), element("b")])),
    );
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("General").await.unwrap(),
        Find::One(Target {
            id: "a".into(),
            ids: vec!["a".into(), "b".into()],
            matches: 2,
            label: Some("General".into()),
            name: None,
        })
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn more_than_five_label_matches_are_ambiguous() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    let ids = ["a", "b", "c", "d", "e", "f"];
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(Value::Array(ids.iter().map(|id| element(id)).collect())),
    );
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("Delete").await.unwrap(),
        Find::Ambiguous(vec!["Delete".into()])
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn name_only_match_falls_through_to_the_second_exact_query() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a")])),
    );
    let wda = Wda::new(transport);

    assert_eq!(wda.find("rowButton").await.unwrap(), one("a"));
    let requests = wda.transport().requests();
    assert_eq!(
        requests.last().unwrap().body,
        Some(json!({
            "using": "predicate string",
            "value": "name == 'rowButton' OR value == 'rowButton'"
        }))
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn contains_one_match_is_used() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    no_elements(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a")])),
    );
    let wda = Wda::new(transport);

    assert_eq!(wda.find("Gen").await.unwrap(), one("a"));
    assert_eq!(
        wda.transport().requests().last().unwrap().body,
        Some(json!({
            "using": "predicate string",
            "value": "label CONTAINS[c] 'Gen' OR name CONTAINS[c] 'Gen'"
        }))
    );
}

#[tokio::test]
async fn no_match_is_none() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    no_elements(&transport);
    no_elements(&transport);
    let wda = Wda::new(transport);

    assert_eq!(wda.find("Nope").await.unwrap(), Find::None);
}

#[tokio::test]
async fn contains_same_label_matches_are_one_target() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    no_elements(&transport);
    transport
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
            ok(json!("General")),
        )
        .expect(
            Method::GET,
            "/session/s1/element/b/attribute/label",
            200,
            ok(json!("general")),
        );
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("Gen").await.unwrap(),
        Find::One(Target {
            id: "a".into(),
            ids: vec!["a".into(), "b".into()],
            matches: 2,
            label: Some("General".into()),
            name: None,
        })
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn contains_distinct_labels_are_ambiguous() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    no_elements(&transport);
    transport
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
            ok(json!("Delete 1")),
        )
        .expect(
            Method::GET,
            "/session/s1/element/b/attribute/label",
            200,
            ok(json!("Delete 2")),
        );
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("Delete").await.unwrap(),
        Find::Ambiguous(vec!["Delete 1".into(), "Delete 2".into()])
    );
}

#[tokio::test]
async fn more_than_five_matches_are_ambiguous_even_with_one_label() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    let ids = ["a", "b", "c", "d", "e", "f"];
    no_elements(&transport);
    no_elements(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(Value::Array(ids.iter().map(|id| element(id)).collect())),
    );
    for id in &ids[..5] {
        transport.expect(
            Method::GET,
            &format!("/session/s1/element/{id}/attribute/label"),
            200,
            ok(json!("Delete")),
        );
    }
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("Delete").await.unwrap(),
        Find::Ambiguous(vec!["Delete".into()])
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn escapes_quotes_in_predicate() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    no_elements(&transport);
    no_elements(&transport);
    let wda = Wda::new(transport);

    wda.find(r"it's a\b").await.unwrap();

    let predicates: Vec<String> = wda
        .transport()
        .requests()
        .iter()
        .filter_map(|r| r.body.as_ref()?["value"].as_str().map(str::to_owned))
        .filter(|value| value.contains("it"))
        .collect();
    assert_eq!(predicates.len(), 3);
    assert_eq!(predicates[0], r"label == 'it\'s a\\b'");
    assert!(
        predicates[1].contains(r"name == 'it\'s a\\b'"),
        "{predicates:?}"
    );
    assert!(
        predicates[2].contains(r"label CONTAINS[c] 'it\'s a\\b'"),
        "{predicates:?}"
    );
}

#[tokio::test]
async fn other_http_errors_surface() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        500,
        json!({"value": {"error": "unknown error"}}),
    );
    let wda = Wda::new(transport);

    assert!(matches!(
        wda.find("x").await,
        Err(WdaError::Http { status: 500, .. })
    ));
}

#[tokio::test]
async fn stale_element_on_click_is_its_own_error() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        404,
        json!({"value": {"error": "stale element reference", "message": "gone"}}),
    );
    let wda = Wda::new(transport);

    assert!(matches!(wda.click("a").await, Err(WdaError::StaleElement)));
}

#[tokio::test]
async fn other_404_errors_stay_http() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/element/a/click",
        404,
        json!({"value": {"error": "no such element"}}),
    );
    let wda = Wda::new(transport);

    assert!(matches!(
        wda.click("a").await,
        Err(WdaError::Http { status: 404, .. })
    ));
}

#[tokio::test]
async fn status_and_locked_need_no_session() {
    let transport = ScriptedTransport::new();
    transport
        .expect(Method::GET, "/status", 200, status_with_session("s1"))
        .expect(Method::GET, "/wda/locked", 200, ok(json!(true)));
    let wda = Wda::new(transport);

    let status = wda.status().await.unwrap();
    assert!(status.ready);
    assert_eq!(status.session_id.as_deref(), Some("s1"));
    assert!(wda.locked().await.unwrap());
    wda.transport().assert_drained();
}

#[tokio::test]
async fn tap_sends_touch_pointer_actions() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(Method::POST, "/session/s1/actions", 200, ok(Value::Null));
    let wda = Wda::new(transport);

    wda.tap(10.0, 20.0).await.unwrap();

    let body = wda
        .transport()
        .requests()
        .last()
        .unwrap()
        .body
        .clone()
        .unwrap();
    let actions = &body["actions"][0]["actions"];
    assert_eq!(body["actions"][0]["parameters"]["pointerType"], "touch");
    assert_eq!(actions[0]["type"], "pointerMove");
    assert_eq!(actions[0]["x"], 10.0);
    assert_eq!(actions[0]["y"], 20.0);
    assert_eq!(actions[1]["type"], "pointerDown");
    assert_eq!(actions[2]["type"], "pause");
    assert_eq!(actions[3]["type"], "pointerUp");
}

#[tokio::test]
async fn type_text_sends_one_key_per_char() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(Method::POST, "/session/s1/wda/keys", 200, ok(Value::Null));
    let wda = Wda::new(transport);

    wda.type_text("hi!").await.unwrap();

    assert_eq!(
        wda.transport().requests().last().unwrap().body,
        Some(json!({"value": ["h", "i", "!"]}))
    );
}

#[tokio::test]
async fn click_and_press_home() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport
        .expect(
            Method::POST,
            "/session/s1/element/a/click",
            200,
            ok(Value::Null),
        )
        .expect(Method::POST, "/wda/homescreen", 200, ok(Value::Null));
    let wda = Wda::new(transport);

    wda.click("a").await.unwrap();
    wda.press(crate::wda::Button::Home).await.unwrap();
    wda.transport().assert_drained();
}

#[tokio::test]
async fn swipe_up_drags_through_the_middle_of_the_screen() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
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
    let wda = Wda::new(transport);

    wda.swipe(crate::wda::Direction::Up).await.unwrap();

    let body = wda
        .transport()
        .requests()
        .last()
        .unwrap()
        .body
        .clone()
        .unwrap();
    assert_eq!(body["fromX"], 200.0);
    assert_eq!(body["toX"], 200.0);
    assert_eq!(body["fromY"], 640.0);
    assert_eq!(body["toY"], 160.0);
}

fn back_buttons(transport: &ScriptedTransport, ids: &[&str]) {
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(Value::Array(ids.iter().map(|id| element(id)).collect())),
    );
}

fn expect_edge_drag(transport: &ScriptedTransport) {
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
}

fn assert_edge_drag(wda: &Wda<ScriptedTransport>) {
    let body = wda
        .transport()
        .requests()
        .last()
        .unwrap()
        .body
        .clone()
        .unwrap();
    assert_eq!(body["fromX"], 2.0);
    assert_eq!(body["fromY"], 400.0);
    assert_eq!(body["toX"], 240.0);
    assert_eq!(body["toY"], 400.0);
}

#[tokio::test]
async fn back_clicks_the_only_back_button() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    back_buttons(&transport, &["b"]);
    transport.expect(
        Method::POST,
        "/session/s1/element/b/click",
        200,
        ok(Value::Null),
    );
    let wda = Wda::new(transport);

    wda.back().await.unwrap();

    let requests = wda.transport().requests();
    assert_eq!(
        requests[requests.len() - 2].body,
        Some(json!({"using": "predicate string", "value": "name == 'BackButton'"}))
    );
    assert!(
        requests
            .iter()
            .all(|r| !r.path.ends_with("dragfromtoforduration"))
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn back_drags_from_the_left_edge_without_a_back_button() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    back_buttons(&transport, &[]);
    expect_edge_drag(&transport);
    let wda = Wda::new(transport);

    wda.back().await.unwrap();

    assert_edge_drag(&wda);
    wda.transport().assert_drained();
}

#[tokio::test]
async fn back_drags_when_several_back_buttons_match() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    back_buttons(&transport, &["b", "c"]);
    expect_edge_drag(&transport);
    let wda = Wda::new(transport);

    wda.back().await.unwrap();

    assert_edge_drag(&wda);
    assert!(
        wda.transport()
            .request_lines()
            .iter()
            .all(|line| !line.ends_with("/click"))
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn back_drags_when_the_back_button_goes_stale() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    back_buttons(&transport, &["b"]);
    transport.expect(
        Method::POST,
        "/session/s1/element/b/click",
        404,
        json!({"value": {"error": "stale element reference", "message": "gone"}}),
    );
    expect_edge_drag(&transport);
    let wda = Wda::new(transport);

    wda.back().await.unwrap();

    assert_edge_drag(&wda);
    wda.transport().assert_drained();
}

#[tokio::test]
async fn back_returns_other_click_errors() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    back_buttons(&transport, &["b"]);
    transport.expect(
        Method::POST,
        "/session/s1/element/b/click",
        500,
        json!({"value": {"error": "unknown error", "message": "boom"}}),
    );
    let wda = Wda::new(transport);

    assert!(matches!(
        wda.back().await,
        Err(WdaError::Http { status: 500, .. })
    ));
    wda.transport().assert_drained();
}

fn rect_body(transport: &ScriptedTransport, id: &str, x: f64, y: f64, width: f64, height: f64) {
    transport.expect(
        Method::GET,
        &format!("/session/s1/element/{id}/rect"),
        200,
        ok(json!({"x": x, "y": y, "width": width, "height": height})),
    );
}

#[tokio::test]
async fn single_control_picks_the_container_of_nested_rects() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    rect_body(&transport, "text", 36.0, 300.0, 200.0, 20.0);
    rect_body(&transport, "button", 20.0, 290.0, 362.0, 50.0);
    let wda = Wda::new(transport);

    let ids = ["text".to_owned(), "button".to_owned()];
    assert_eq!(
        wda.single_control(&ids).await.unwrap(),
        Some("button".to_owned())
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn single_control_rejects_disjoint_rects() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    rect_body(&transport, "a", 20.0, 100.0, 150.0, 50.0);
    rect_body(&transport, "b", 200.0, 100.0, 150.0, 50.0);
    let wda = Wda::new(transport);

    let ids = ["a".to_owned(), "b".to_owned()];
    assert_eq!(wda.single_control(&ids).await.unwrap(), None);
    wda.transport().assert_drained();
}

#[tokio::test]
async fn url_and_app_lifecycle_requests() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport
        .expect(Method::POST, "/session/s1/url", 200, ok(Value::Null))
        .expect(
            Method::POST,
            "/session/s1/wda/apps/launch",
            200,
            ok(Value::Null),
        )
        .expect(
            Method::POST,
            "/session/s1/wda/apps/terminate",
            200,
            ok(json!(true)),
        );
    let wda = Wda::new(transport);

    wda.open_url("https://example.com").await.unwrap();
    wda.launch("com.apple.Preferences").await.unwrap();
    wda.terminate("com.apple.Preferences").await.unwrap();

    let requests = wda.transport().requests();
    assert_eq!(
        requests[2].body,
        Some(json!({"url": "https://example.com"}))
    );
    assert_eq!(
        requests[3].body,
        Some(json!({"bundleId": "com.apple.Preferences"}))
    );
    assert_eq!(
        requests[4].body,
        Some(json!({"bundleId": "com.apple.Preferences"}))
    );
}

#[tokio::test]
async fn screenshot_decodes_base64() {
    let transport = ScriptedTransport::new();
    transport.expect(Method::GET, "/screenshot", 200, ok(json!("aGVs\nbG8=")));
    let wda = Wda::new(transport);

    assert_eq!(wda.screenshot_png().await.unwrap(), b"hello");
}

#[tokio::test]
async fn source_text_lists_visible_labels() {
    let tree = json!({
        "type": "Application", "label": "Settings", "isVisible": "1",
        "children": [
            {"type": "StaticText", "label": "General", "isVisible": "1", "children": []},
            {"type": "StaticText", "label": "Hidden", "isVisible": "0", "children": []},
            {"type": "Other", "label": "Ignored", "isVisible": "1", "children": [
                {"type": "Button", "label": "Back", "isVisible": true, "children": []},
                {"type": "Button", "label": "", "isVisible": "1", "children": []}
            ]}
        ]
    });
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(Method::GET, "/session/s1/source?format=json", 200, ok(tree));
    let wda = Wda::new(transport);

    assert_eq!(wda.source_text().await.unwrap(), "General\nBack");
}

async fn source_text_of(tree: Value) -> String {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(Method::GET, "/session/s1/source?format=json", 200, ok(tree));
    Wda::new(transport).source_text().await.unwrap()
}

fn row(label: &str, y: i64, visible: &str) -> Value {
    json!({
        "type": "Button", "label": label, "isVisible": visible,
        "rect": {"x": 20, "y": y, "width": 362, "height": 50},
        "children": [{
            "type": "StaticText", "label": label, "isVisible": visible,
            "rect": {"x": 36, "y": y + 11, "width": 91, "height": 28}, "children": []
        }]
    })
}

fn screen(children: Vec<Value>) -> Value {
    json!({
        "type": "Application", "isVisible": "1",
        "rect": {"x": 0, "y": 0, "width": 466, "height": 678},
        "children": children
    })
}

#[tokio::test]
async fn source_text_lists_onscreen_rows_reported_invisible() {
    let tree = screen(vec![row("AirDrop", 173, "0"), row("Wi-Fi", 240, "0")]);

    assert_eq!(source_text_of(tree).await, "AirDrop\nWi-Fi");
}

#[tokio::test]
async fn source_text_filters_invisible_rows_by_rect() {
    let tree = screen(vec![
        row("Software Update", -44, "0"),
        row("Offscreen", 900, "0"),
    ]);

    assert_eq!(source_text_of(tree).await, "Software Update");
}

#[tokio::test]
async fn source_text_lists_visible_nodes_without_rect() {
    let tree = screen(vec![json!({
        "type": "StaticText", "label": "No rect", "isVisible": "1", "children": []
    })]);

    assert_eq!(source_text_of(tree).await, "No rect");
}

#[tokio::test]
async fn connection_refused_is_unreachable() {
    let wda = Wda::new(HttpTransport::new("http://127.0.0.1:1"));

    assert!(matches!(wda.locked().await, Err(WdaError::Unreachable(_))));
}

#[tokio::test]
async fn malformed_screenshot_is_malformed() {
    let transport = ScriptedTransport::new();
    transport.expect(Method::GET, "/screenshot", 200, ok(json!("not base64!!")));
    let wda = Wda::new(transport);

    assert!(matches!(
        wda.screenshot_png().await,
        Err(WdaError::Malformed(_))
    ));
}

#[tokio::test]
async fn exact_distinct_matches_are_ambiguous() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    transport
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
            ok(json!("Delete")),
        )
        .expect(
            Method::GET,
            "/session/s1/element/b/attribute/label",
            200,
            ok(json!("Remove")),
        );
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("Delete").await.unwrap(),
        Find::Ambiguous(vec!["Delete".into(), "Remove".into()])
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn settings_on_invalid_session_recreates_the_session() {
    let transport = ScriptedTransport::new();
    transport
        .expect(Method::GET, "/status", 200, status_with_session("s1"))
        .expect(
            Method::POST,
            "/session/s1/appium/settings",
            404,
            invalid_session(),
        )
        .expect(
            Method::POST,
            "/session",
            200,
            json!({"value": {"sessionId": "s2"}, "sessionId": "s2"}),
        )
        .expect(
            Method::POST,
            "/session/s2/appium/settings",
            200,
            ok(Value::Null),
        )
        .expect(
            Method::POST,
            "/session/s2/elements",
            200,
            ok(json!([element("a")])),
        );
    let wda = Wda::new(transport);

    assert_eq!(wda.find("General").await.unwrap(), labelled("a", "General"));
    wda.transport().assert_drained();
}

#[tokio::test]
async fn settings_on_invalid_session_twice_is_session_lost() {
    let transport = ScriptedTransport::new();
    transport
        .expect(Method::GET, "/status", 200, status_with_session("s1"))
        .expect(
            Method::POST,
            "/session/s1/appium/settings",
            404,
            invalid_session(),
        )
        .expect(
            Method::POST,
            "/session",
            200,
            json!({"value": {"sessionId": "s2"}, "sessionId": "s2"}),
        )
        .expect(
            Method::POST,
            "/session/s2/appium/settings",
            404,
            invalid_session(),
        );
    let wda = Wda::new(transport);

    assert!(matches!(
        wda.find("General").await,
        Err(WdaError::SessionLost)
    ));
}

#[tokio::test]
async fn queued_transport_error_surfaces() {
    let transport = ScriptedTransport::new();
    transport.expect_err(
        Method::GET,
        "/wda/locked",
        WdaError::Unreachable("down".into()),
    );
    let wda = Wda::new(transport);

    assert!(matches!(wda.locked().await, Err(WdaError::Unreachable(reason)) if reason == "down"));
}

#[tokio::test]
async fn error_bodies_are_capped_on_character_boundaries() {
    let transport = ScriptedTransport::new();
    transport
        .expect(
            Method::GET,
            "/wda/locked",
            500,
            json!({"m": "é".repeat(2000)}),
        )
        .expect(
            Method::GET,
            "/wda/locked",
            200,
            json!({"value": "é".repeat(2000)}),
        );
    let wda = Wda::new(transport);

    let Err(WdaError::Http { body, .. }) = wda.locked().await else {
        panic!("expected an HTTP error");
    };
    assert_eq!(body.chars().count(), 301);
    assert!(body.ends_with('…'));
    let Err(WdaError::Malformed(reason)) = wda.locked().await else {
        panic!("expected a malformed error");
    };
    assert_eq!(reason.chars().count(), 301);
}

fn no_elements(transport: &ScriptedTransport) {
    transport.expect(Method::POST, "/session/s1/elements", 200, ok(json!([])));
}

fn two_matches(transport: &ScriptedTransport) {
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("a"), element("b")])),
    );
}

fn attribute(transport: &ScriptedTransport, id: &str, attribute: &str, value: &str) {
    transport.expect(
        Method::GET,
        &format!("/session/s1/element/{id}/attribute/{attribute}"),
        200,
        ok(json!(value)),
    );
}

#[tokio::test]
async fn unlabelled_matches_are_compared_by_name() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    two_matches(&transport);
    attribute(&transport, "a", "label", "");
    attribute(&transport, "a", "name", "rowButton");
    attribute(&transport, "b", "label", "");
    attribute(&transport, "b", "name", "rowButton");
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("rowButton").await.unwrap(),
        Find::One(Target {
            id: "a".into(),
            ids: vec!["a".into(), "b".into()],
            matches: 2,
            label: Some(String::new()),
            name: Some("rowButton".into()),
        })
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn matches_without_label_or_name_are_distinct() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    no_elements(&transport);
    two_matches(&transport);
    for id in ["a", "b"] {
        attribute(&transport, id, "label", "");
        attribute(&transport, id, "name", "");
    }
    let wda = Wda::new(transport);

    assert_eq!(
        wda.find("x").await.unwrap(),
        Find::Ambiguous(vec!["<unlabelled>".into(), "<unlabelled>".into()])
    );
    wda.transport().assert_drained();
}

#[tokio::test]
async fn return_key_labels_query_only_keyboard_buttons() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(json!([element("k"), element("m")])),
    );
    attribute(&transport, "k", "label", "done");
    attribute(&transport, "m", "label", "send");
    transport.expect(Method::POST, "/session/s1/elements", 200, ok(json!([])));
    let wda = Wda::new(transport);

    assert_eq!(wda.return_key_labels().await.unwrap(), ["done", "send"]);
    assert!(wda.return_key_labels().await.unwrap().is_empty());

    let query = wda.transport().requests()[2].body.clone().unwrap();
    assert_eq!(query["using"], "class chain");
    let chain = query["value"].as_str().unwrap();
    assert!(
        chain.starts_with("**/XCUIElementTypeKeyboard/**/XCUIElementTypeButton[`"),
        "{chain}"
    );
    assert!(chain.contains("label ==[c] 'send'"), "{chain}");
    wda.transport().assert_drained();
}

#[tokio::test]
async fn return_key_labels_read_at_most_five_candidates() {
    let transport = ScriptedTransport::new();
    join_s1(&transport);
    let ids = ["a", "b", "c", "d", "e", "f"];
    transport.expect(
        Method::POST,
        "/session/s1/elements",
        200,
        ok(Value::Array(ids.iter().map(|id| element(id)).collect())),
    );
    for id in &ids[..5] {
        attribute(&transport, id, "label", "done");
    }
    let wda = Wda::new(transport);

    assert_eq!(wda.return_key_labels().await.unwrap().len(), 5);
    wda.transport().assert_drained();
}

#[tokio::test]
async fn unreachable_reasons_are_bounded() {
    let long_url = format!("http://127.0.0.1:1/{}", "a".repeat(2000));
    let wda = Wda::new(HttpTransport::new(&long_url));

    let Err(WdaError::Unreachable(reason)) = wda.locked().await else {
        panic!("expected unreachable");
    };
    assert!(reason.chars().count() <= 301, "{}", reason.len());
}
