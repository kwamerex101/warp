use super::*;

#[test]
fn requests_and_notifications_are_json_rpc() {
    assert_eq!(
        request_body(3, "tools/list", json!({})),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {} })
    );
    let notification = notification_body("notifications/initialized");
    assert_eq!(notification["method"], "notifications/initialized");
    assert!(notification.get("id").is_none());
}

#[test]
fn json_reply_is_matched_by_id() {
    let body = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#;
    assert_eq!(parse_reply(false, body, 2), Ok(json!({ "tools": [] })));
    assert!(matches!(
        parse_reply(false, body, 9),
        Err(McpError::Malformed(_))
    ));
}

#[test]
fn json_batch_reply_is_searched() {
    let body = r#"[{"jsonrpc":"2.0","method":"notifications/message","params":{}},
                   {"jsonrpc":"2.0","id":5,"result":{"ok":true}}]"#;
    assert_eq!(parse_reply(false, body, 5), Ok(json!({ "ok": true })));
}

#[test]
fn sse_reply_skips_notifications_and_joins_data_lines() {
    let body = "event: message\n\
                data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{}}\n\
                \n\
                : keep-alive comment\n\
                id: 7\n\
                event: message\n\
                data: {\"jsonrpc\":\"2.0\",\n\
                data:  \"id\":4,\"result\":{\"value\":1}}\n\
                \n";
    assert_eq!(parse_reply(true, body, 4), Ok(json!({ "value": 1 })));
}

#[test]
fn sse_event_data_handles_crlf_and_a_missing_trailing_blank_line() {
    let body = "data: {\"a\":1}\r\n\r\ndata:{\"b\":2}";
    assert_eq!(sse_event_data(body), ["{\"a\":1}", "{\"b\":2}"]);
}

#[test]
fn rpc_errors_are_reported() {
    let body = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"Unknown tool"}}"#;
    assert_eq!(
        parse_reply(false, body, 1),
        Err(McpError::Rpc("Unknown tool".to_string()))
    );
    assert!(matches!(
        parse_reply(false, "not json", 1),
        Err(McpError::Malformed(_))
    ));
}

#[test]
fn tool_results_prefer_structured_content() {
    let result = json!({
        "content": [{ "type": "text", "text": "ignored" }],
        "structuredContent": { "issues": [] },
    });
    assert_eq!(
        tool_result_json("list_issues", &result),
        Ok(json!({ "issues": [] }))
    );
}

#[test]
fn tool_results_fall_back_to_json_text() {
    let result = json!({
        "content": [
            { "type": "text", "text": "Here are your issues:" },
            { "type": "text", "text": "{\"issues\":[{\"id\":\"ENG-1\"}]}" },
        ],
    });
    assert_eq!(
        tool_result_json("list_issues", &result),
        Ok(json!({ "issues": [{ "id": "ENG-1" }] }))
    );
    let prose_only = json!({ "content": [{ "type": "text", "text": "No JSON here" }] });
    assert!(matches!(
        tool_result_json("list_issues", &prose_only),
        Err(McpError::Malformed(_))
    ));
}

#[test]
fn tool_errors_are_reported() {
    let result = json!({
        "isError": true,
        "content": [{ "type": "text", "text": "Invalid argument: assignee" }],
    });
    assert_eq!(
        tool_result_json("list_issues", &result),
        Err(McpError::Tool(
            "list_issues".to_string(),
            "Invalid argument: assignee".to_string()
        ))
    );
}

#[test]
fn input_properties_come_from_the_schema() {
    let tool = json!({
        "name": "list_issues",
        "inputSchema": { "type": "object", "properties": { "assignee": {}, "cursor": {} } },
    });
    let mut properties = input_properties(&tool);
    properties.sort();
    assert_eq!(properties, ["assignee", "cursor"]);
    assert!(input_properties(&json!({ "name": "bare" })).is_empty());
}
