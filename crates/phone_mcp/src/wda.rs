//! A client for WebDriverAgent's HTTP API.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::Mutex;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const W3C_ELEMENT_KEY: &str = "element-6066-11e4-a52e-4f735466cecf";
const MAX_ERROR_TEXT_CHARS: usize = 300;
const MAX_LABELS_CHECKED: usize = 5;
/// Points of slack when deciding that one rectangle holds another.
const RECT_TOLERANCE: f64 = 1.0;
const TAP_HOLD_MS: u64 = 50;
const SWIPE_SECONDS: f64 = 0.3;
const BACK_EDGE_X: f64 = 2.0;
const UNLABELLED: &str = "<unlabelled>";
/// The English titles iOS gives the return key for each `UIReturnKeyType`.
const RETURN_KEY_TITLES: [&str; 12] = [
    "return",
    "go",
    "google",
    "join",
    "next",
    "route",
    "search",
    "send",
    "yahoo",
    "done",
    "emergency call",
    "continue",
];

#[derive(Debug)]
pub(crate) enum WdaError {
    /// WDA did not answer (connection refused, timeout, broken transport).
    Unreachable(String),
    /// WDA answered with a non-success HTTP status.
    Http { status: u16, body: String },
    /// WDA answered successfully but the body could not be decoded.
    Malformed(String),
    /// The session id was rejected again right after a new session was created.
    SessionLost,
    /// The element WDA was asked to act on is no longer on screen, so nothing was done.
    StaleElement,
}

impl fmt::Display for WdaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(reason) => write!(f, "WebDriverAgent is unreachable: {reason}"),
            Self::Http { status, body } => {
                write!(f, "WebDriverAgent returned HTTP {status}: {body}")
            }
            Self::Malformed(reason) => {
                write!(f, "WebDriverAgent sent an unreadable response: {reason}")
            }
            Self::SessionLost => write!(f, "the WebDriverAgent session was lost"),
            Self::StaleElement => write!(f, "the element is no longer on screen"),
        }
    }
}

impl std::error::Error for WdaError {}

/// Sends one HTTP request to WDA and returns the status code with the JSON body.
#[async_trait]
pub(crate) trait Transport: Send + Sync {
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), WdaError>;
}

#[async_trait]
impl<T: Transport + ?Sized> Transport for Arc<T> {
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), WdaError> {
        (**self).request(method, path, body).await
    }
}

pub(crate) struct HttpTransport {
    base: String,
    client: reqwest::Client,
}

impl HttpTransport {
    pub(crate) fn new(base_url: &str) -> Self {
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .expect("a client with only a timeout configured always builds");
        Self {
            base: base_url.trim_end_matches('/').to_owned(),
            client,
        }
    }
}

#[async_trait]
impl Transport for HttpTransport {
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), WdaError> {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| WdaError::Unreachable(bounded(&error.to_string())))?;
        let status = response.status().as_u16();
        let text = response
            .text()
            .await
            .map_err(|error| WdaError::Unreachable(bounded(&error.to_string())))?;
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok((status, value))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WdaStatus {
    pub ready: bool,
    pub session_id: Option<String>,
}

/// The element a find settled on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Target {
    pub id: String,
    /// Every element taken as this target, `id` first.
    pub ids: Vec<String>,
    /// How many matching elements were taken as this one target because they share its text.
    pub matches: usize,
    /// The label, when the find already read it.
    pub label: Option<String>,
    /// The name, when the find already read it.
    pub name: Option<String>,
}

impl Target {
    pub(crate) fn single(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            ids: vec![id.to_owned()],
            matches: 1,
            label: None,
            name: None,
        }
    }
}

/// An element's rectangle in screen points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn area(&self) -> f64 {
        self.width * self.height
    }

    fn contains(&self, inner: &Rect) -> bool {
        inner.x >= self.x - RECT_TOLERANCE
            && inner.y >= self.y - RECT_TOLERANCE
            && inner.x + inner.width <= self.x + self.width + RECT_TOLERANCE
            && inner.y + inner.height <= self.y + self.height + RECT_TOLERANCE
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Find {
    One(Target),
    None,
    /// Several different elements match; holds their distinct labels, `<unlabelled>` for an
    /// element with neither label nor name.
    Ambiguous(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Button {
    Home,
}

/// The direction the finger moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

struct SessionState {
    id: String,
    settings_applied: bool,
}

pub(crate) struct Wda<T: Transport> {
    transport: T,
    session: Mutex<Option<SessionState>>,
}

impl<T: Transport> Wda<T> {
    pub(crate) fn new(transport: T) -> Self {
        Self {
            transport,
            session: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn transport(&self) -> &T {
        &self.transport
    }

    pub(crate) async fn status(&self) -> Result<WdaStatus, WdaError> {
        let body = self.call(Method::GET, "/status", None).await?;
        Ok(WdaStatus {
            ready: body["value"]["ready"].as_bool().unwrap_or(false),
            session_id: body["sessionId"].as_str().map(str::to_owned),
        })
    }

    pub(crate) async fn locked(&self) -> Result<bool, WdaError> {
        let body = self.call(Method::GET, "/wda/locked", None).await?;
        body["value"].as_bool().ok_or_else(|| malformed(&body))
    }

    pub(crate) async fn find(&self, text: &str) -> Result<Find, WdaError> {
        let raw = text;
        let text = escape_predicate(text);
        if !raw.is_empty() {
            let by_label = format!("label == '{text}'");
            match self.find_matching(&by_label, Some(raw)).await? {
                Find::None => {}
                found => return Ok(found),
            }
        }
        let exact = format!("name == '{text}' OR value == '{text}'");
        match self.find_matching(&exact, None).await? {
            Find::None => {}
            found => return Ok(found),
        }
        let contains = format!("label CONTAINS[c] '{text}' OR name CONTAINS[c] '{text}'");
        self.find_matching(&contains, None).await
    }

    /// Collapses the elements matching `predicate` to one target, or reports them as ambiguous.
    /// Elements are compared by label, falling back to name; one with neither is never the same
    /// as another. `known_label` is the label every match is known to have, which skips reading
    /// the labels.
    async fn find_matching(
        &self,
        predicate: &str,
        known_label: Option<&str>,
    ) -> Result<Find, WdaError> {
        let body = self
            .session_call(Method::POST, "/elements", Some(using(predicate)))
            .await?;
        let ids = element_ids(&body)?;
        if let Some(label) = known_label {
            return Ok(match ids.as_slice() {
                [] => Find::None,
                [first, ..] if ids.len() <= MAX_LABELS_CHECKED => Find::One(Target {
                    id: first.clone(),
                    ids: ids.clone(),
                    matches: ids.len(),
                    label: Some(label.to_owned()),
                    name: None,
                }),
                _ => Find::Ambiguous(vec![label.to_owned()]),
            });
        }
        match ids.as_slice() {
            [] => return Ok(Find::None),
            [only] => return Ok(Find::One(Target::single(only))),
            _ => {}
        }

        let mut read = Vec::new();
        for id in ids.iter().take(MAX_LABELS_CHECKED) {
            let label = self.label(id).await?;
            let name = if label.is_empty() {
                Some(self.name(id).await?)
            } else {
                None
            };
            read.push((label, name));
        }
        let mut distinct: Vec<&str> = Vec::new();
        let mut unlabelled = 0;
        for (label, name) in &read {
            let text = if label.is_empty() {
                name.as_deref().unwrap_or_default()
            } else {
                label
            };
            if text.is_empty() {
                unlabelled += 1;
            } else if !distinct.iter().any(|seen| seen.eq_ignore_ascii_case(text)) {
                distinct.push(text);
            }
        }
        if ids.len() <= MAX_LABELS_CHECKED && unlabelled == 0 && distinct.len() == 1 {
            let (label, name) = read.swap_remove(0);
            return Ok(Find::One(Target {
                id: ids[0].clone(),
                ids: ids.clone(),
                matches: ids.len(),
                label: Some(label),
                name,
            }));
        }
        let mut labels: Vec<String> = distinct.into_iter().map(str::to_owned).collect();
        labels.extend(std::iter::repeat_n(UNLABELLED.to_owned(), unlabelled));
        Ok(Find::Ambiguous(labels))
    }

    /// The labels of the keys that may be the on-screen keyboard's return key, at most
    /// five, empty when no keyboard is up.
    ///
    /// One class-chain query limited to the keyboard's buttons finds the key by the titles iOS
    /// gives it, so the lookup reads a few labels instead of every key's. A keyboard in another
    /// language matches nothing and is treated as having no return key.
    pub(crate) async fn return_key_labels(&self) -> Result<Vec<String>, WdaError> {
        let titles = RETURN_KEY_TITLES
            .iter()
            .map(|title| format!("label ==[c] '{title}'"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let chain = format!(
            "**/XCUIElementTypeKeyboard/**/XCUIElementTypeButton[`name ==[c] 'return' OR {titles}`]"
        );
        let body = self
            .session_call(
                Method::POST,
                "/elements",
                Some(json!({"using": "class chain", "value": chain})),
            )
            .await?;
        let mut labels = Vec::new();
        for id in element_ids(&body)?.iter().take(MAX_LABELS_CHECKED) {
            labels.push(self.label(id).await?);
        }
        Ok(labels)
    }

    /// The accessibility label of an element, empty when it has none.
    pub(crate) async fn label(&self, element: &str) -> Result<String, WdaError> {
        self.attribute(element, "label").await
    }

    /// The accessibility identifier or name of an element, empty when it has none.
    pub(crate) async fn name(&self, element: &str) -> Result<String, WdaError> {
        self.attribute(element, "name").await
    }

    async fn attribute(&self, element: &str, attribute: &str) -> Result<String, WdaError> {
        let body = self
            .session_call(
                Method::GET,
                &format!("/element/{element}/attribute/{attribute}"),
                None,
            )
            .await?;
        Ok(body["value"].as_str().unwrap_or_default().to_owned())
    }

    pub(crate) async fn click(&self, element: &str) -> Result<(), WdaError> {
        self.session_call(
            Method::POST,
            &format!("/element/{element}/click"),
            Some(json!({})),
        )
        .await
        .map(drop)
    }

    /// The on-screen rectangle of an element.
    pub(crate) async fn rect(&self, element: &str) -> Result<Rect, WdaError> {
        let body = self
            .session_call(Method::GET, &format!("/element/{element}/rect"), None)
            .await?;
        let value = &body["value"];
        match (
            value["x"].as_f64(),
            value["y"].as_f64(),
            value["width"].as_f64(),
            value["height"].as_f64(),
        ) {
            (Some(x), Some(y), Some(width), Some(height)) => Ok(Rect {
                x,
                y,
                width,
                height,
            }),
            _ => Err(malformed(&body)),
        }
    }

    /// The id of the one control that `ids` make up, when the largest element's rectangle holds
    /// all the others, as a button does its own text. `None` when they are separate controls.
    pub(crate) async fn single_control(&self, ids: &[String]) -> Result<Option<String>, WdaError> {
        let mut rects = Vec::with_capacity(ids.len());
        for id in ids {
            rects.push(self.rect(id).await?);
        }
        let container = rects
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.area().total_cmp(&b.area()))
            .map(|(index, _)| index);
        Ok(container.and_then(|index| {
            let outer = &rects[index];
            rects
                .iter()
                .all(|inner| outer.contains(inner))
                .then(|| ids[index].clone())
        }))
    }

    pub(crate) async fn tap(&self, x: f64, y: f64) -> Result<(), WdaError> {
        let body = json!({"actions": [{
            "type": "pointer",
            "id": "finger1",
            "parameters": {"pointerType": "touch"},
            "actions": [
                {"type": "pointerMove", "duration": 0, "x": x, "y": y},
                {"type": "pointerDown", "button": 0},
                {"type": "pause", "duration": TAP_HOLD_MS},
                {"type": "pointerUp", "button": 0},
            ],
        }]});
        self.session_call(Method::POST, "/actions", Some(body))
            .await
            .map(drop)
    }

    pub(crate) async fn type_text(&self, text: &str) -> Result<(), WdaError> {
        let keys: Vec<String> = text.chars().map(String::from).collect();
        self.session_call(Method::POST, "/wda/keys", Some(json!({"value": keys})))
            .await
            .map(drop)
    }

    pub(crate) async fn press(&self, button: Button) -> Result<(), WdaError> {
        match button {
            Button::Home => self
                .call(Method::POST, "/wda/homescreen", None)
                .await
                .map(drop),
        }
    }

    pub(crate) async fn swipe(&self, direction: Direction) -> Result<(), WdaError> {
        let (width, height) = self.window_size().await?;
        let (mid_x, mid_y) = (width / 2.0, height / 2.0);
        let (from, to) = match direction {
            Direction::Up => ((mid_x, height * 0.8), (mid_x, height * 0.2)),
            Direction::Down => ((mid_x, height * 0.2), (mid_x, height * 0.8)),
            Direction::Left => ((width * 0.8, mid_y), (width * 0.2, mid_y)),
            Direction::Right => ((width * 0.2, mid_y), (width * 0.8, mid_y)),
        };
        self.drag(from, to).await
    }

    /// Goes back by clicking the navigation bar's back button when the screen has exactly one,
    /// which works where the edge swipe is unreliable. Otherwise, or when that button goes
    /// stale, swipes in from the left edge, which iOS treats as the navigation back gesture.
    pub(crate) async fn back(&self) -> Result<(), WdaError> {
        let body = self
            .session_call(
                Method::POST,
                "/elements",
                Some(using("name == 'BackButton'")),
            )
            .await?;
        if let [only] = element_ids(&body)?.as_slice() {
            match self.click(only).await {
                Err(WdaError::StaleElement) => {}
                result => return result,
            }
        }
        let (width, height) = self.window_size().await?;
        self.drag((BACK_EDGE_X, height / 2.0), (width * 0.6, height / 2.0))
            .await
    }

    pub(crate) async fn open_url(&self, url: &str) -> Result<(), WdaError> {
        self.session_call(Method::POST, "/url", Some(json!({"url": url})))
            .await
            .map(drop)
    }

    pub(crate) async fn launch(&self, bundle_id: &str) -> Result<(), WdaError> {
        self.session_call(
            Method::POST,
            "/wda/apps/launch",
            Some(json!({"bundleId": bundle_id})),
        )
        .await
        .map(drop)
    }

    pub(crate) async fn terminate(&self, bundle_id: &str) -> Result<(), WdaError> {
        self.session_call(
            Method::POST,
            "/wda/apps/terminate",
            Some(json!({"bundleId": bundle_id})),
        )
        .await
        .map(drop)
    }

    pub(crate) async fn screenshot_png(&self) -> Result<Vec<u8>, WdaError> {
        let body = self.call(Method::GET, "/screenshot", None).await?;
        let encoded: String = body["value"]
            .as_str()
            .ok_or_else(|| malformed(&body))?
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        STANDARD.decode(encoded).map_err(|error| {
            WdaError::Malformed(format!("screenshot is not valid base64: {error}"))
        })
    }

    /// The labels of on-screen static text and buttons, one per line.
    pub(crate) async fn source_text(&self) -> Result<String, WdaError> {
        let body = self
            .session_call(Method::GET, "/source?format=json", None)
            .await?;
        let tree = match &body["value"] {
            Value::String(text) => serde_json::from_str(text).map_err(|_| malformed(&body))?,
            other => other.clone(),
        };
        let mut labels = Vec::new();
        collect_labels(&tree, rect_of(&tree), &mut labels);
        Ok(labels.join("\n"))
    }

    async fn window_size(&self) -> Result<(f64, f64), WdaError> {
        let body = self.session_call(Method::GET, "/window/size", None).await?;
        let size = &body["value"];
        match (size["width"].as_f64(), size["height"].as_f64()) {
            (Some(width), Some(height)) => Ok((width, height)),
            _ => Err(malformed(&body)),
        }
    }

    async fn drag(&self, from: (f64, f64), to: (f64, f64)) -> Result<(), WdaError> {
        let body = json!({
            "fromX": from.0, "fromY": from.1, "toX": to.0, "toY": to.1, "duration": SWIPE_SECONDS,
        });
        self.session_call(Method::POST, "/wda/dragfromtoforduration", Some(body))
            .await
            .map(drop)
    }

    /// A request outside any session.
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, WdaError> {
        let (status, body) = self.transport.request(method, path, body).await?;
        ensure_success(status, &body)?;
        Ok(body)
    }

    async fn session_call(
        &self,
        method: Method,
        suffix: &str,
        body: Option<Value>,
    ) -> Result<Value, WdaError> {
        let (status, body) = self.session_raw(method, suffix, body).await?;
        ensure_success(status, &body)?;
        Ok(body)
    }

    /// Sends `/session/{id}{suffix}`, re-creating the session once if WDA says it is gone.
    async fn session_raw(
        &self,
        method: Method,
        suffix: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), WdaError> {
        let mut recreated = false;
        loop {
            if let Some(id) = self.ensure_session(recreated).await? {
                let (status, response) = self
                    .transport
                    .request(
                        method.clone(),
                        &format!("/session/{id}{suffix}"),
                        body.clone(),
                    )
                    .await?;
                if !is_invalid_session(status, &response) {
                    return Ok((status, response));
                }
                self.forget_session(&id).await;
            }
            if recreated {
                return Err(WdaError::SessionLost);
            }
            recreated = true;
        }
    }

    async fn forget_session(&self, id: &str) {
        let mut session = self.session.lock().await;
        if session.as_ref().is_some_and(|state| state.id == id) {
            *session = None;
        }
    }

    /// Returns the current session id, or `None` if WDA rejected the session while its settings
    /// were being applied (the session is then forgotten). With no session held it joins the one
    /// WDA reports as active, unless `create_new` is set, and creates one only if there is none.
    async fn ensure_session(&self, create_new: bool) -> Result<Option<String>, WdaError> {
        let mut session = self.session.lock().await;
        if session.is_none() {
            let joined = if create_new {
                None
            } else {
                self.status().await?.session_id
            };
            let id = match joined {
                Some(id) => id,
                None => self.create_session().await?,
            };
            *session = Some(SessionState {
                id,
                settings_applied: false,
            });
        }
        let state = session.as_mut().expect("the session was just set");
        if !state.settings_applied {
            let body = json!({"settings": {"waitForIdleTimeout": 0, "animationCoolOffTimeout": 0}});
            let (status, response) = self
                .transport
                .request(
                    Method::POST,
                    &format!("/session/{}/appium/settings", state.id),
                    Some(body),
                )
                .await?;
            if is_invalid_session(status, &response) {
                *session = None;
                return Ok(None);
            }
            ensure_success(status, &response)?;
            state.settings_applied = true;
        }
        Ok(Some(state.id.clone()))
    }

    async fn create_session(&self) -> Result<String, WdaError> {
        let body = json!({"capabilities": {"alwaysMatch": {}}});
        let response = self.call(Method::POST, "/session", Some(body)).await?;
        response["value"]["sessionId"]
            .as_str()
            .or_else(|| response["sessionId"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| malformed(&response))
    }
}

fn using(predicate: &str) -> Value {
    json!({"using": "predicate string", "value": predicate})
}

/// Escapes for a single-quoted NSPredicate string literal.
fn escape_predicate(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'")
}

fn element_ids(body: &Value) -> Result<Vec<String>, WdaError> {
    body["value"]
        .as_array()
        .ok_or_else(|| malformed(body))?
        .iter()
        .map(|element| element_id(element).ok_or_else(|| malformed(body)))
        .collect()
}

fn element_id(element: &Value) -> Option<String> {
    element[W3C_ELEMENT_KEY]
        .as_str()
        .or_else(|| element["ELEMENT"].as_str())
        .map(str::to_owned)
}

fn wda_error_name(body: &Value) -> Option<&str> {
    body["value"]["error"].as_str()
}

fn is_invalid_session(status: u16, body: &Value) -> bool {
    status == 404 && wda_error_name(body) == Some("invalid session id")
}

fn ensure_success(status: u16, body: &Value) -> Result<(), WdaError> {
    if (200..300).contains(&status) {
        Ok(())
    } else if status == 404 && wda_error_name(body) == Some("stale element reference") {
        Err(WdaError::StaleElement)
    } else {
        Err(WdaError::Http {
            status,
            body: bounded(&body.to_string()),
        })
    }
}

/// Cuts WDA-supplied text short, so an error body can't flood the agent.
fn bounded(text: &str) -> String {
    match text.char_indices().nth(MAX_ERROR_TEXT_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn malformed(body: &Value) -> WdaError {
    WdaError::Malformed(bounded(&format!("unexpected response: {body}")))
}

fn is_visible(node: &Value) -> bool {
    match &node["isVisible"] {
        Value::Bool(visible) => *visible,
        Value::String(visible) => visible == "1" || visible == "true",
        Value::Number(visible) => visible.as_i64() == Some(1),
        Value::Null | Value::Array(_) | Value::Object(_) => false,
    }
}

/// A node's `(x, y, width, height)`, when its `rect` is complete.
fn rect_of(node: &Value) -> Option<[f64; 4]> {
    let rect = &node["rect"];
    Some([
        rect["x"].as_f64()?,
        rect["y"].as_f64()?,
        rect["width"].as_f64()?,
        rect["height"].as_f64()?,
    ])
}

fn overlaps(node: &Value, screen: [f64; 4]) -> bool {
    let Some([x, y, width, height]) = rect_of(node) else {
        return false;
    };
    let [screen_x, screen_y, screen_width, screen_height] = screen;
    width > 0.0
        && height > 0.0
        && x < screen_x + screen_width
        && x + width > screen_x
        && y < screen_y + screen_height
        && y + height > screen_y
}

/// Some iOS versions report `isVisible` as 0 for rows that are on screen, so the rect is
/// checked against the screen as well.
fn collect_labels(node: &Value, screen: Option<[f64; 4]>, labels: &mut Vec<String>) {
    let is_text = matches!(node["type"].as_str(), Some("StaticText" | "Button"));
    if let Some(label) = node["label"].as_str()
        && is_text
        && !label.is_empty()
        && (is_visible(node) || screen.is_some_and(|screen| overlaps(node, screen)))
        && labels.last().map(String::as_str) != Some(label)
    {
        labels.push(label.to_owned());
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            collect_labels(child, screen, labels);
        }
    }
}

#[cfg(test)]
#[path = "wda_tests.rs"]
mod tests;
