//! OAuth 2.0 sign-in with Linear's MCP authorization server: dynamic client registration
//! (RFC 7591), PKCE, the authorize URL with a resource indicator (RFC 8707), the one-shot loopback
//! callback and the token endpoint (`specs/linear-panel.md`).

use std::fmt;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use instant::Instant;
use rand::RngCore as _;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use url::Url;

pub const CALLBACK_PORT: u16 = 53682;
pub const REDIRECT_URI: &str = "http://127.0.0.1:53682/callback";
/// Registered alongside [`REDIRECT_URI`] so either loopback spelling is accepted.
const LOCALHOST_REDIRECT_URI: &str = "http://localhost:53682/callback";
const CALLBACK_PATH: &str = "/callback";
const ISSUER: &str = "https://mcp.linear.app";
const AUTHORIZE_URL: &str = "https://mcp.linear.app/authorize";
/// Also the revocation endpoint, per the server's metadata.
const TOKEN_URL: &str = "https://mcp.linear.app/token";
const REGISTER_URL: &str = "https://mcp.linear.app/register";
/// The protected resource the tokens are for (RFC 8707).
pub const RESOURCE: &str = "https://mcp.linear.app/mcp";
const SCOPE: &str = "read";
const CLIENT_NAME: &str = "Lazy Terminal";

/// How long the loopback listener waits for the browser.
pub const CALLBACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(100);
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REQUEST_BYTES: usize = 8 * 1024;
const VERIFIER_LEN: usize = 64;
const UNRESERVED: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
/// Refresh this long before the access token expires, so a request never races the expiry.
const EXPIRY_MARGIN_SECS: i64 = 60;
const MAX_ERROR_DESCRIPTION_CHARS: usize = 200;

/// A PKCE code verifier and its S256 challenge (RFC 7636).
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn generate() -> Self {
        // Rejection sampling keeps every character equally likely, since 256 isn't a multiple
        // of the alphabet size.
        let limit = 256 / UNRESERVED.len() * UNRESERVED.len();
        let mut bytes = [0u8; VERIFIER_LEN];
        let mut verifier = String::with_capacity(VERIFIER_LEN);
        while verifier.len() < VERIFIER_LEN {
            OsRng.fill_bytes(&mut bytes);
            let accepted = bytes
                .iter()
                .map(|byte| *byte as usize)
                .filter(|byte| *byte < limit)
                .map(|byte| UNRESERVED[byte % UNRESERVED.len()] as char)
                .take(VERIFIER_LEN - verifier.len());
            verifier.extend(accepted);
        }
        Self::from_verifier(verifier)
    }

    pub fn from_verifier(verifier: String) -> Self {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
        }
    }
}

/// An unguessable `state` value that ties the callback to this sign-in attempt.
pub fn random_state() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn authorize_url(client_id: &str, state: &str, code_challenge: &str) -> String {
    let mut url = Url::parse(AUTHORIZE_URL).expect("authorize URL is valid");
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPE)
        .append_pair("state", state)
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("resource", RESOURCE);
    url.into()
}

/// A public client registered with Linear's MCP authorization server. Kept across sign-outs so
/// each Connect doesn't register a new client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRegistration {
    pub client_id: String,
    /// The redirect URI this registration was made for; a different one means registering again.
    pub redirect_uri: String,
}

/// The RFC 7591 registration request for a public loopback client.
pub fn registration_request() -> serde_json::Value {
    json!({
        "client_name": CLIENT_NAME,
        "redirect_uris": [REDIRECT_URI, LOCALHOST_REDIRECT_URI],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "scope": SCOPE,
    })
}

#[derive(Deserialize)]
struct RegistrationResponse {
    client_id: String,
    redirect_uris: Option<Vec<String>>,
}

pub fn parse_registration_response(body: &str) -> Result<ClientRegistration, OAuthError> {
    let response: RegistrationResponse = serde_json::from_str(body)
        .map_err(|err| OAuthError::Malformed(format!("registration response: {err}")))?;
    if response.client_id.is_empty() {
        return Err(OAuthError::Malformed("empty client ID".to_string()));
    }
    let registered = response
        .redirect_uris
        .is_none_or(|uris| uris.iter().any(|uri| uri == REDIRECT_URI));
    if !registered {
        return Err(OAuthError::Malformed(
            "the registration doesn't include Warp's callback URL".to_string(),
        ));
    }
    Ok(ClientRegistration {
        client_id: response.client_id,
        redirect_uri: REDIRECT_URI.to_string(),
    })
}

impl ClientRegistration {
    pub fn is_current(&self) -> bool {
        self.redirect_uri == REDIRECT_URI
    }
}

pub async fn register_client(
    client: &http_client::Client,
) -> Result<ClientRegistration, OAuthError> {
    let response = client
        .post(REGISTER_URL)
        .json(&registration_request())
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|err| OAuthError::Http(err.without_url().to_string()))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|err| OAuthError::Http(err.without_url().to_string()))?;
    if !status.is_success() {
        return Err(error_from_response(status.as_u16(), &body));
    }
    parse_registration_response(&body)
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallbackError {
    #[error("the sign-in response didn't match this sign-in attempt")]
    StateMismatch,
    #[error("the sign-in response came from an unexpected server")]
    IssuerMismatch,
    #[error("Linear didn't complete the sign-in: {0}")]
    Denied(String),
    #[error("the sign-in response had no authorization code")]
    MissingCode,
}

/// Parses the request target the browser sent to the loopback listener. Returns `None` for
/// any path other than the callback, otherwise the authorization code or why it is unusable.
pub fn parse_callback(target: &str, expected_state: &str) -> Option<Result<String, CallbackError>> {
    let url = Url::parse("http://localhost")
        .and_then(|base| base.join(target))
        .ok()?;
    if url.path() != CALLBACK_PATH {
        return None;
    }
    let mut code = None;
    let mut state = None;
    let mut issuer = None;
    let mut error = None;
    let mut error_description = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "iss" => issuer = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            "error_description" => error_description = Some(value.into_owned()),
            _ => {}
        }
    }
    // A response with the wrong state may be forged, so nothing else in it is trusted.
    if state.as_deref() != Some(expected_state) {
        return Some(Err(CallbackError::StateMismatch));
    }
    // RFC 9207: the server advertises the `iss` parameter, so a different issuer is a mix-up.
    if issuer.is_some_and(|issuer| issuer != ISSUER) {
        return Some(Err(CallbackError::IssuerMismatch));
    }
    if let Some(error) = error {
        let reason: String = error_description
            .filter(|description| !description.is_empty())
            .unwrap_or(error)
            .chars()
            .take(MAX_ERROR_DESCRIPTION_CHARS)
            .collect();
        return Some(Err(CallbackError::Denied(reason)));
    }
    Some(
        code.filter(|code| !code.is_empty())
            .ok_or(CallbackError::MissingCode),
    )
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("port {CALLBACK_PORT} is in use, so the sign-in callback can't be received")]
    PortInUse,
    #[error("couldn't listen for the sign-in callback: {0}")]
    Listener(String),
    #[error("sign-in timed out")]
    TimedOut,
    #[error("sign-in was cancelled")]
    Cancelled,
    #[error("{0}")]
    Callback(#[from] CallbackError),
    #[error("couldn't reach Linear: {0}")]
    Http(String),
    #[error("Linear no longer recognises Warp's app registration")]
    InvalidClient,
    #[error("Linear rejected the sign-in grant")]
    InvalidGrant,
    #[error("Linear rejected the request (HTTP {0})")]
    Status(u16),
    #[error("unexpected response from Linear: {0}")]
    Malformed(String),
}

#[derive(Deserialize)]
struct ErrorResponse {
    error: String,
}

/// Classifies a failed OAuth response by its RFC 6749 `error` code, falling back to the status.
pub fn error_from_response(status: u16, body: &str) -> OAuthError {
    let code = serde_json::from_str::<ErrorResponse>(body)
        .map(|response| response.error)
        .unwrap_or_default();
    match code.as_str() {
        "invalid_client" | "unauthorized_client" => OAuthError::InvalidClient,
        "invalid_grant" => OAuthError::InvalidGrant,
        _ => OAuthError::Status(status),
    }
}

/// The tokens kept in secure storage.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix seconds.
    pub expires_at: i64,
}

impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl TokenSet {
    pub fn expires_soon(&self, now: i64) -> bool {
        now + EXPIRY_MARGIN_SECS >= self.expires_at
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
}

/// Used if a response leaves out `expires_in`; a short guess makes the next request refresh.
const DEFAULT_EXPIRES_IN_SECS: i64 = 3600;

pub fn parse_token_response(body: &str, now: i64) -> Result<TokenSet, OAuthError> {
    let response: TokenResponse = serde_json::from_str(body)
        .map_err(|err| OAuthError::Malformed(format!("token response: {err}")))?;
    if response.access_token.is_empty() {
        return Err(OAuthError::Malformed("empty access token".to_string()));
    }
    Ok(TokenSet {
        access_token: response.access_token,
        refresh_token: response.refresh_token.filter(|token| !token.is_empty()),
        expires_at: now + response.expires_in.unwrap_or(DEFAULT_EXPIRES_IN_SECS),
    })
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

async fn post_form(
    client: &http_client::Client,
    url: &str,
    form: &[(&str, &str)],
) -> Result<String, OAuthError> {
    let response = client
        .post(url)
        .form(form)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|err| OAuthError::Http(err.without_url().to_string()))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|err| OAuthError::Http(err.without_url().to_string()))?;
    if !status.is_success() {
        return Err(error_from_response(status.as_u16(), &body));
    }
    Ok(body)
}

pub async fn exchange_code(
    client: &http_client::Client,
    client_id: &str,
    code: &str,
    code_verifier: &str,
) -> Result<TokenSet, OAuthError> {
    let body = post_form(
        client,
        TOKEN_URL,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", client_id),
            ("code_verifier", code_verifier),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    parse_token_response(&body, now_secs())
}

/// Trades the refresh token for a new pair. Keeps the old refresh token if Linear doesn't send
/// a new one.
pub async fn refresh(
    client: &http_client::Client,
    client_id: &str,
    refresh_token: &str,
) -> Result<TokenSet, OAuthError> {
    let body = post_form(
        client,
        TOKEN_URL,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    let mut tokens = parse_token_response(&body, now_secs())?;
    if tokens.refresh_token.is_none() {
        tokens.refresh_token = Some(refresh_token.to_string());
    }
    Ok(tokens)
}

/// Revokes both tokens (RFC 7009). Best effort: sign-out already deleted them locally.
pub async fn revoke(client: &http_client::Client, client_id: &str, tokens: &TokenSet) {
    let mut pairs = vec![(tokens.access_token.as_str(), "access_token")];
    if let Some(refresh_token) = &tokens.refresh_token {
        pairs.push((refresh_token.as_str(), "refresh_token"));
    }
    for (token, hint) in pairs {
        if let Err(err) = post_form(
            client,
            TOKEN_URL,
            &[
                ("token", token),
                ("token_type_hint", hint),
                ("client_id", client_id),
            ],
        )
        .await
        {
            log::warn!("Failed to revoke the Linear {hint}: {err}");
        }
    }
}

/// A bound loopback socket waiting for the browser to come back from Linear.
pub struct CallbackListener {
    listener: TcpListener,
}

impl CallbackListener {
    pub fn bind() -> Result<Self, OAuthError> {
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, CALLBACK_PORT);
        let listener = TcpListener::bind(address).map_err(|err| match err.kind() {
            ErrorKind::AddrInUse => OAuthError::PortInUse,
            _ => OAuthError::Listener(err.to_string()),
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|err| OAuthError::Listener(err.to_string()))?;
        Ok(Self { listener })
    }

    /// Blocks until the callback arrives, `timeout` passes or `cancel` is set, answering each
    /// browser request on the way. Closes the socket when it returns.
    pub fn wait_for_code(
        self,
        expected_state: &str,
        timeout: Duration,
        cancel: &Arc<AtomicBool>,
    ) -> Result<String, OAuthError> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(OAuthError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(OAuthError::TimedOut);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(result) = handle_connection(stream, expected_state) {
                        return result.map_err(OAuthError::from);
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(ACCEPT_POLL_INTERVAL);
                }
                Err(err) => log::warn!("Linear sign-in listener failed to accept: {err}"),
            }
        }
    }
}

/// Answers one browser request. Returns `None` when it wasn't the callback.
fn handle_connection(
    mut stream: TcpStream,
    expected_state: &str,
) -> Option<Result<String, CallbackError>> {
    // Accepted sockets inherit the listener's non-blocking mode on macOS.
    if let Err(err) = stream
        .set_nonblocking(false)
        .and_then(|()| stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT)))
    {
        log::warn!("Linear sign-in listener couldn't configure a connection: {err}");
        return None;
    }
    let target = read_request_target(&mut stream)?;
    let outcome = parse_callback(&target, expected_state);
    let (status, body) = match &outcome {
        None => ("404 Not Found", "Not found.".to_string()),
        Some(Ok(_)) => (
            "200 OK",
            "Signed in to Linear. You can close this tab and go back to Warp.".to_string(),
        ),
        Some(Err(err)) => (
            "400 Bad Request",
            format!("Linear sign-in failed: {err}. You can close this tab."),
        ),
    };
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Warp · Linear</title></head>\
         <body style=\"font-family: -apple-system, sans-serif; padding: 48px\"><p>{}</p></body>\
         </html>",
        html_escape(&body)
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    if let Err(err) = stream.write_all(response.as_bytes()) {
        log::warn!("Linear sign-in listener couldn't answer the browser: {err}");
    }
    outcome
}

/// Reads the request head and returns the target of a `GET`.
fn read_request_target(stream: &mut TcpStream) -> Option<String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        if buffer.len() >= MAX_REQUEST_BYTES {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(err) => {
                log::warn!("Linear sign-in listener couldn't read a request: {err}");
                return None;
            }
        }
    }
    request_target(&String::from_utf8_lossy(&buffer)).map(str::to_string)
}

/// The target of a `GET` request line, e.g. `/callback?code=…` from `GET /callback?code=… HTTP/1.1`.
pub fn request_target(request: &str) -> Option<&str> {
    let mut parts = request.lines().next()?.split_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some("GET"), Some(target), Some(version)) if version.starts_with("HTTP/") => Some(target),
        _ => None,
    }
}

fn html_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;
