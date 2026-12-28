//! The few pieces of the Chrome DevTools Protocol the browser tools need.

use std::time::Duration;

use async_tungstenite::WebSocketStream;
use async_tungstenite::tokio::{ConnectStream, connect_async};
use async_tungstenite::tungstenite::Message;
use futures::StreamExt as _;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;
use url::Url;

const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub(crate) enum CdpError {
    #[error("The Browser panel isn't running. Call browser_open first.")]
    NotRunning,
    #[error("Refusing to connect to the DevTools address {0}, which is not on this machine")]
    NotLocal(String),
    #[error("Cannot connect to the Browser panel: {0}. Retry, or call browser_open again.")]
    Connect(String),
    #[error(
        "The Browser panel did not answer {0} in time. The page may be showing a dialog or be \
         busy; ask the user to check the panel, then retry."
    )]
    Timeout(&'static str),
    #[error("The Browser panel connection failed during {method}: {message}. Retry the tool.")]
    Failed {
        method: &'static str,
        message: String,
    },
}

/// One page as `/json/list` describes it.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Target {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, rename = "webSocketDebuggerUrl")]
    pub web_socket_url: Option<String>,
}

pub(crate) fn http_client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(HTTP_TIMEOUT)
        .build()
}

/// The first page of the browser listening on `port`, or `NotRunning` if there is none.
pub(crate) async fn page_target(client: &reqwest::Client, port: u16) -> Result<Target, CdpError> {
    let targets: Vec<Target> = client
        .get(format!("http://127.0.0.1:{port}/json/list"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| CdpError::NotRunning)?
        .json()
        .await
        .map_err(|_| CdpError::NotRunning)?;
    targets
        .into_iter()
        .find(|target| target.kind == "page")
        .ok_or(CdpError::NotRunning)
}

fn check_local(address: &str) -> Result<(), CdpError> {
    let local = Url::parse(address).is_ok_and(|url| {
        url.scheme() == "ws" && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
    });
    if local {
        Ok(())
    } else {
        Err(CdpError::NotLocal(address.to_owned()))
    }
}

/// A DevTools connection to one page.
pub(crate) struct Connection {
    socket: WebSocketStream<ConnectStream>,
    next_id: u64,
}

impl Connection {
    pub async fn open(target: &Target) -> Result<Self, CdpError> {
        let Some(address) = target.web_socket_url.as_deref() else {
            return Err(CdpError::Connect(
                "the page offers no debugger address".to_owned(),
            ));
        };
        check_local(address)?;
        let (socket, _) = timeout(COMMAND_TIMEOUT, connect_async(address))
            .await
            .map_err(|_| CdpError::Timeout("the connection"))?
            .map_err(|error| CdpError::Connect(error.to_string()))?;
        Ok(Self { socket, next_id: 1 })
    }

    /// Sends one command and returns its result, skipping any events that arrive first.
    pub async fn send(&mut self, method: &'static str, params: Value) -> Result<Value, CdpError> {
        let id = self.next_id;
        self.next_id += 1;
        timeout(COMMAND_TIMEOUT, self.exchange(id, method, params))
            .await
            .map_err(|_| CdpError::Timeout(method))?
    }

    async fn exchange(
        &mut self,
        id: u64,
        method: &'static str,
        params: Value,
    ) -> Result<Value, CdpError> {
        let failed = |message: String| CdpError::Failed { method, message };
        let request = json!({ "id": id, "method": method, "params": params }).to_string();
        self.socket
            .send(Message::text(request))
            .await
            .map_err(|error| failed(error.to_string()))?;
        while let Some(message) = self.socket.next().await {
            let message = message.map_err(|error| failed(error.to_string()))?;
            let Message::Text(text) = message else {
                continue;
            };
            let mut reply: Value =
                serde_json::from_str(text.as_str()).map_err(|error| failed(error.to_string()))?;
            if reply["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(error) = reply.get("error") {
                return Err(failed(
                    error["message"].as_str().unwrap_or("unknown error").into(),
                ));
            }
            return Ok(reply["result"].take());
        }
        Err(failed("the connection closed".to_owned()))
    }

    /// Runs `expression` in the page and returns its value.
    pub async fn evaluate(&mut self, expression: &str) -> Result<Value, CdpError> {
        let method = "Runtime.evaluate";
        let mut reply = self
            .send(
                method,
                json!({ "expression": expression, "returnByValue": true }),
            )
            .await?;
        if let Some(details) = reply.get("exceptionDetails") {
            let message = details["exception"]["description"]
                .as_str()
                .or_else(|| details["text"].as_str())
                .unwrap_or("the page script failed");
            return Err(CdpError::Failed {
                method,
                message: message.to_owned(),
            });
        }
        Ok(reply["result"]["value"].take())
    }
}

#[cfg(test)]
#[path = "cdp_tests.rs"]
mod tests;
