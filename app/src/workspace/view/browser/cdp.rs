//! Chrome DevTools Protocol message shapes: requests out, responses and events in.

use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct CdpRequest {
    pub id: u64,
    pub method: &'static str,
    pub params: Value,
    pub session_id: Option<String>,
}

impl CdpRequest {
    pub fn to_json(&self) -> String {
        let mut message = json!({
            "id": self.id,
            "method": self.method,
            "params": self.params,
        });
        if let Some(session_id) = &self.session_id {
            message["sessionId"] = json!(session_id);
        }
        message.to_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CdpIncoming {
    Response {
        id: u64,
        result: Result<Value, String>,
    },
    Event(CdpEvent),
}

#[derive(Clone, Debug, PartialEq)]
pub enum CdpEvent {
    ScreencastFrame {
        session_id: Option<String>,
        data_b64: String,
        frame_ack_id: u64,
        meta: FrameMeta,
    },
    FrameNavigated {
        session_id: Option<String>,
        url: String,
        is_main: bool,
    },
    NavigatedWithinDocument {
        session_id: Option<String>,
        url: String,
    },
    TargetCreated(TargetInfo),
    TargetInfoChanged(TargetInfo),
    TargetDestroyed {
        target_id: String,
    },
    JavascriptDialogOpening {
        session_id: Option<String>,
        kind: DialogKind,
        message: String,
        default_prompt: String,
    },
    FileChooserOpened {
        session_id: Option<String>,
    },
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TargetInfo {
    pub target_id: String,
    pub kind: String,
    pub url: String,
    pub attached: bool,
    pub opener_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    BeforeUnload,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameMeta {
    pub device_width: f32,
    pub device_height: f32,
    pub offset_top: f32,
    pub page_scale_factor: f32,
}

/// Parses one WebSocket text message. Returns `None` for text that is not a CDP response or
/// event; a recognised event with an unmodelled method or malformed params is `Event(Other)`.
pub fn parse_incoming(text: &str) -> Option<CdpIncoming> {
    let message: Value = serde_json::from_str(text).ok()?;
    if let Some(id) = message.get("id").and_then(Value::as_u64) {
        let result = match message.get("error") {
            Some(error) => Err(error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_owned()),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        return Some(CdpIncoming::Response { id, result });
    }
    let method = message.get("method")?.as_str()?;
    let params = message.get("params").unwrap_or(&Value::Null);
    let session_id = message
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(CdpIncoming::Event(
        parse_event(method, params, session_id).unwrap_or(CdpEvent::Other),
    ))
}

fn parse_event(method: &str, params: &Value, session_id: Option<String>) -> Option<CdpEvent> {
    match method {
        "Page.screencastFrame" => {
            let metadata = params.get("metadata")?;
            Some(CdpEvent::ScreencastFrame {
                session_id,
                data_b64: params.get("data")?.as_str()?.to_owned(),
                frame_ack_id: params.get("sessionId")?.as_u64()?,
                meta: FrameMeta {
                    device_width: number(metadata, "deviceWidth")?,
                    device_height: number(metadata, "deviceHeight")?,
                    offset_top: number(metadata, "offsetTop").unwrap_or(0.),
                    page_scale_factor: number(metadata, "pageScaleFactor").unwrap_or(1.),
                },
            })
        }
        "Page.frameNavigated" => {
            let frame = params.get("frame")?;
            Some(CdpEvent::FrameNavigated {
                session_id,
                url: frame.get("url")?.as_str()?.to_owned(),
                is_main: frame.get("parentId").is_none_or(Value::is_null),
            })
        }
        "Page.navigatedWithinDocument" => Some(CdpEvent::NavigatedWithinDocument {
            session_id,
            url: params.get("url")?.as_str()?.to_owned(),
        }),
        "Target.targetCreated" => Some(CdpEvent::TargetCreated(parse_target(params)?)),
        "Target.targetInfoChanged" => Some(CdpEvent::TargetInfoChanged(parse_target(params)?)),
        "Target.targetDestroyed" => Some(CdpEvent::TargetDestroyed {
            target_id: params.get("targetId")?.as_str()?.to_owned(),
        }),
        "Page.javascriptDialogOpening" => Some(CdpEvent::JavascriptDialogOpening {
            session_id,
            kind: match params.get("type")?.as_str()? {
                "alert" => DialogKind::Alert,
                "confirm" => DialogKind::Confirm,
                "prompt" => DialogKind::Prompt,
                "beforeunload" => DialogKind::BeforeUnload,
                _ => return None,
            },
            message: params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            default_prompt: params
                .get("defaultPrompt")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }),
        "Page.fileChooserOpened" => Some(CdpEvent::FileChooserOpened { session_id }),
        _ => None,
    }
}

fn number(object: &Value, key: &str) -> Option<f32> {
    object.get(key)?.as_f64().map(|value| value as f32)
}

fn parse_target(params: &Value) -> Option<TargetInfo> {
    let info = params.get("targetInfo")?;
    Some(TargetInfo {
        target_id: info.get("targetId")?.as_str()?.to_owned(),
        kind: info.get("type")?.as_str()?.to_owned(),
        url: info
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        attached: info
            .get("attached")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        opener_id: info
            .get("openerId")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

#[cfg(test)]
#[path = "cdp_tests.rs"]
mod tests;
