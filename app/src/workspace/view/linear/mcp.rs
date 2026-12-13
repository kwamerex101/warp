//! A minimal MCP client over streamable HTTP: `initialize`, `tools/list` and `tools/call` as
//! JSON-RPC POSTs whose replies arrive either as JSON or as a server-sent event stream.

use std::time::Duration;

use serde_json::{Value, json};

pub const SERVER_URL: &str = "https://mcp.linear.app/mcp";
const PROTOCOL_VERSION: &str = "2025-06-18";
const SESSION_HEADER: &str = "mcp-session-id";
const PROTOCOL_HEADER: &str = "mcp-protocol-version";
const ACCEPT: &str = "application/json, text/event-stream";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ERROR_CHARS: usize = 300;

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum McpError {
    #[error("Linear rejected the access token")]
    Unauthorized,
    #[error("couldn't reach Linear: {0}")]
    Http(String),
    #[error("Linear returned HTTP {0}")]
    Status(u16),
    #[error("Linear returned an error: {0}")]
    Rpc(String),
    #[error("Linear's {0} tool reported an error: {1}")]
    Tool(String, String),
    #[error("unexpected response from Linear: {0}")]
    Malformed(String),
}

pub fn request_body(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification_body(method: &str) -> Value {
    json!({ "jsonrpc": "2.0", "method": method })
}

/// The `data` payloads of each event in a `text/event-stream` body.
pub fn sse_event_data(body: &str) -> Vec<String> {
    let mut events = Vec::new();
    let mut data: Vec<&str> = Vec::new();
    for line in body.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            if !data.is_empty() {
                events.push(data.join("\n"));
                data.clear();
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("data:") {
            data.push(value.strip_prefix(' ').unwrap_or(value));
        }
    }
    events
}

/// Finds the reply to request `id` in a response body, whether plain JSON (one message or a
/// batch) or an event stream that may also carry server notifications.
pub fn parse_reply(is_event_stream: bool, body: &str, id: u64) -> Result<Value, McpError> {
    let messages: Vec<Value> = if is_event_stream {
        sse_event_data(body)
            .iter()
            .filter_map(|data| serde_json::from_str(data).ok())
            .collect()
    } else {
        match serde_json::from_str(body).map_err(|err| McpError::Malformed(err.to_string()))? {
            Value::Array(batch) => batch,
            message => vec![message],
        }
    };
    let reply = messages
        .into_iter()
        .find(|message| message.get("id").and_then(Value::as_u64) == Some(id))
        .ok_or_else(|| McpError::Malformed(format!("no reply to request {id}")))?;
    if let Some(error) = reply.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(McpError::Rpc(truncate(message)));
    }
    reply
        .get("result")
        .cloned()
        .ok_or_else(|| McpError::Malformed("reply has no result".to_string()))
}

fn truncate(text: &str) -> String {
    text.chars().take(MAX_ERROR_CHARS).collect()
}

/// The JSON a `tools/call` result carries: `structuredContent` when present, otherwise the
/// first text content that parses as JSON.
pub fn tool_result_json(tool: &str, result: &Value) -> Result<Value, McpError> {
    let texts: Vec<&str> = result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect();
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let message = texts.first().copied().unwrap_or("no details");
        return Err(McpError::Tool(tool.to_string(), truncate(message)));
    }
    if let Some(structured) = result
        .get("structuredContent")
        .filter(|value| value.is_object())
    {
        return Ok(structured.clone());
    }
    texts
        .iter()
        .find_map(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| McpError::Malformed(format!("{tool} didn't return JSON")))
}

/// The property names a tool's `inputSchema` accepts.
pub fn input_properties(tool: &Value) -> Vec<String> {
    tool.get("inputSchema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .map(|properties| properties.keys().cloned().collect())
        .unwrap_or_default()
}

/// One initialized MCP session.
pub struct Session<'a> {
    client: &'a http_client::Client,
    access_token: &'a str,
    session_id: Option<String>,
    next_id: u64,
}

impl<'a> Session<'a> {
    /// Runs the `initialize` handshake.
    pub async fn connect(
        client: &'a http_client::Client,
        access_token: &'a str,
    ) -> Result<Self, McpError> {
        let mut session = Self {
            client,
            access_token,
            session_id: None,
            next_id: 1,
        };
        let version = warp_core::channel::ChannelState::app_version().unwrap_or("dev");
        session
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": "Lazy Terminal", "version": version },
                }),
            )
            .await?;
        session
            .post(&notification_body("notifications/initialized"))
            .await?;
        Ok(session)
    }

    pub async fn list_tools(&mut self) -> Result<Vec<Value>, McpError> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("tools/list", params).await?;
            if let Some(page) = result.get("tools").and_then(Value::as_array) {
                tools.extend(page.iter().cloned());
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|next| !next.is_empty())
                .map(str::to_string);
            if cursor.is_none() {
                return Ok(tools);
            }
        }
    }

    pub async fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Value, McpError> {
        let result = self
            .request(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await?;
        tool_result_json(name, &result)
    }

    /// Ends the session on the server. Best effort.
    pub async fn close(self) {
        let Some(session_id) = &self.session_id else {
            return;
        };
        if let Err(err) = self
            .client
            .delete(SERVER_URL)
            .bearer_auth(self.access_token)
            .header(SESSION_HEADER, session_id.as_str())
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
        {
            log::debug!(
                "Failed to close the Linear MCP session: {}",
                err.without_url()
            );
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        let (is_event_stream, body) = self.post(&request_body(id, method, params)).await?;
        parse_reply(is_event_stream, &body, id)
    }

    /// POSTs one message and returns whether the reply is an event stream, and its body.
    async fn post(&mut self, message: &Value) -> Result<(bool, String), McpError> {
        let mut request = self
            .client
            .post(SERVER_URL)
            .bearer_auth(self.access_token)
            .header("accept", ACCEPT)
            .json(message)
            .timeout(REQUEST_TIMEOUT);
        if let Some(session_id) = &self.session_id {
            request = request
                .header(SESSION_HEADER, session_id.as_str())
                .header(PROTOCOL_HEADER, PROTOCOL_VERSION);
        }
        let response = request
            .send()
            .await
            .map_err(|err| McpError::Http(err.without_url().to_string()))?;
        let status = response.status();
        if status == http_client::StatusCode::UNAUTHORIZED {
            return Err(McpError::Unauthorized);
        }
        if !status.is_success() {
            return Err(McpError::Status(status.as_u16()));
        }
        if let Some(session_id) = response
            .headers()
            .get(SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
        {
            self.session_id = Some(session_id.to_string());
        }
        let is_event_stream = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|content_type| content_type.starts_with("text/event-stream"));
        let body = response
            .text()
            .await
            .map_err(|err| McpError::Http(err.without_url().to_string()))?;
        Ok((is_event_stream, body))
    }
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
