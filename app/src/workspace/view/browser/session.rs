//! One browser-level CDP WebSocket shared by every page target through flattened sessions, so
//! following a different tab never needs a reconnect.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_compat::Compat;
use async_tungstenite::WebSocketStream;
use async_tungstenite::tokio::{ConnectStream, connect_async};
use async_tungstenite::tungstenite::Message;
use futures::channel::oneshot;
use futures::lock::Mutex as AsyncMutex;
use futures::stream::SplitSink;
use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};

use super::cdp::{CdpEvent, CdpIncoming, CdpRequest, parse_incoming};
use super::chrome::fetch_version;

const SEND_TIMEOUT: Duration = Duration::from_secs(10);

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;
type Sink = SplitSink<WebSocketStream<ConnectStream>, Message>;

pub struct CdpSession {
    sink: AsyncMutex<Sink>,
    pending: Pending,
    next_id: AtomicU64,
    events: async_channel::Receiver<CdpEvent>,
}

impl CdpSession {
    pub async fn connect_browser() -> Result<Self, String> {
        let version = fetch_version().await?;
        let url = version
            .get("webSocketDebuggerUrl")
            .and_then(Value::as_str)
            .ok_or("Chrome did not report a WebSocket debugger URL")?
            .to_owned();
        let (stream, _) = Compat::new(connect_async(url))
            .await
            .map_err(|err| format!("Failed to connect to Chrome: {err}"))?;
        let (sink, mut stream) = stream.split();

        let pending = Pending::default();
        let (event_tx, events) = async_channel::unbounded();
        let loop_pending = pending.clone();
        std::thread::Builder::new()
            .name("browser-cdp-read".to_owned())
            .spawn(move || {
                futures::executor::block_on(Compat::new(async move {
                    while let Some(message) = stream.next().await {
                        let text = match message {
                            Ok(Message::Text(text)) => text,
                            Ok(Message::Close(_)) | Err(_) => break,
                            Ok(_) => continue,
                        };
                        match parse_incoming(text.as_str()) {
                            Some(CdpIncoming::Response { id, result }) => {
                                let waiter = loop_pending
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .remove(&id);
                                if let Some(waiter) = waiter {
                                    let _ = waiter.send(result);
                                }
                            }
                            Some(CdpIncoming::Event(event)) => {
                                if event_tx.send(event).await.is_err() {
                                    break;
                                }
                            }
                            None => {}
                        }
                    }
                    // Dropping the senders fails every in-flight request instead of hanging it.
                    loop_pending
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clear();
                }));
            })
            .map_err(|err| format!("Failed to start the CDP reader: {err}"))?;

        Ok(Self {
            sink: AsyncMutex::new(sink),
            pending,
            next_id: AtomicU64::new(1),
            events,
        })
    }

    pub async fn send(
        &self,
        method: &'static str,
        params: Value,
        session_id: Option<String>,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.lock_pending().insert(id, tx);

        let request = CdpRequest {
            id,
            method,
            params,
            session_id,
        };
        let sent = Compat::new(async {
            self.sink
                .lock()
                .await
                .send(Message::text(request.to_json()))
                .await
        })
        .await;
        if let Err(err) = sent {
            self.lock_pending().remove(&id);
            return Err(format!("Failed to send {method}: {err}"));
        }

        let answered = async {
            rx.await
                .map_err(|_| format!("Connection closed before {method} was answered"))?
        };
        let timed_out = async {
            async_io::Timer::after(SEND_TIMEOUT).await;
            self.lock_pending().remove(&id);
            Err(format!("{method} timed out"))
        };
        futures_lite::future::or(answered, timed_out).await
    }

    pub fn events(&self) -> async_channel::Receiver<CdpEvent> {
        self.events.clone()
    }

    /// Attaches with a flattened session and returns its session id.
    pub async fn attach_to_target(&self, target_id: &str) -> Result<String, String> {
        let result = self
            .send(
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                None,
            )
            .await?;
        result
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "Target.attachToTarget returned no sessionId".to_owned())
    }

    fn lock_pending(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<u64, oneshot::Sender<Result<Value, String>>>> {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
