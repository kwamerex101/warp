//! A scripted [`Transport`] that stands in for WebDriverAgent.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use reqwest::Method;
use serde_json::Value;

use crate::wda::{Transport, WdaError};

/// A request the scripted transport received.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RecordedRequest {
    pub method: Method,
    pub path: String,
    pub body: Option<Value>,
}

struct Expectation {
    method: Method,
    path: String,
    result: Result<(u16, Value), WdaError>,
}

/// Answers requests from a queue of expected `(method, path)` pairs, in order, and records every
/// request it receives. A request that does not match the next expectation panics, so a test
/// fails at the call that went wrong.
#[derive(Default)]
pub(crate) struct ScriptedTransport {
    expected: Mutex<VecDeque<Expectation>>,
    recorded: Mutex<Vec<RecordedRequest>>,
}

impl ScriptedTransport {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Queues the answer to the next request, which must be `method path`.
    pub(crate) fn expect(&self, method: Method, path: &str, status: u16, body: Value) -> &Self {
        self.expect_result(method, path, Ok((status, body)))
    }

    /// Queues a transport failure as the answer to the next request, which must be `method path`.
    pub(crate) fn expect_err(&self, method: Method, path: &str, error: WdaError) -> &Self {
        self.expect_result(method, path, Err(error))
    }

    fn expect_result(
        &self,
        method: Method,
        path: &str,
        result: Result<(u16, Value), WdaError>,
    ) -> &Self {
        self.expected.lock().unwrap().push_back(Expectation {
            method,
            path: path.to_owned(),
            result,
        });
        self
    }

    pub(crate) fn requests(&self) -> Vec<RecordedRequest> {
        self.recorded.lock().unwrap().clone()
    }

    /// The `(method, path)` of every request received, for compact assertions.
    pub(crate) fn request_lines(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|request| format!("{} {}", request.method, request.path))
            .collect()
    }

    /// Panics if an expected request never arrived.
    pub(crate) fn assert_drained(&self) {
        let expected = self.expected.lock().unwrap();
        assert!(
            expected.is_empty(),
            "expected requests never received: {:?}",
            expected
                .iter()
                .map(|e| format!("{} {}", e.method, e.path))
                .collect::<Vec<_>>()
        );
    }
}

#[async_trait]
impl Transport for ScriptedTransport {
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), WdaError> {
        self.recorded.lock().unwrap().push(RecordedRequest {
            method: method.clone(),
            path: path.to_owned(),
            body,
        });
        let next = self.expected.lock().unwrap().pop_front();
        match next {
            Some(e) if e.method == method && e.path == path => e.result,
            Some(e) => panic!(
                "unexpected request {method} {path}; next expected was {} {}",
                e.method, e.path
            ),
            None => panic!("unexpected request {method} {path}; nothing was expected"),
        }
    }
}
