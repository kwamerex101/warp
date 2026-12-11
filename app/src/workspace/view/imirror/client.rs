//! Loopback HTTP client for iMirror's embed server: discovery, launch, status, frames and input.
//! See `specs/imirror-embed.md` for the wire format.

use std::fmt;
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;
use std::time::Duration;

use async_compat::Compat;
use command::r#async::Command;
use pathfinder_geometry::vector::Vector2I;
use serde::{Deserialize, Serialize};
use warpui::image_cache::{CustomImageFormat, CustomImageHeader};

const BUNDLE_ID: &str = "com.local.imirror";
const SUPPORTED_DISCOVERY_VERSION: u64 = 1;
const TOKEN_HEX_LEN: usize = 64;
const FRAME_SEQ_HEADER: &str = "x-frame-seq";

/// Long-polls wait up to 1 s server-side; this leaves room for encoding and transfer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

/// The contents of `embed.json` once validated.
#[derive(Clone, PartialEq, Eq)]
pub struct Discovery {
    pub port: u16,
    token: String,
    pub pid: i32,
}

impl fmt::Debug for Discovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Discovery")
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .field("pid", &self.pid)
            .finish()
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum DiscoveryError {
    #[error("no home directory")]
    NoHomeDirectory,
    #[error("discovery file is missing")]
    Missing,
    #[error("discovery file is unreadable: {0}")]
    Unreadable(String),
    #[error("discovery file is not owned by this user or is writable by others")]
    UnsafePermissions,
    #[error("discovery file is malformed: {0}")]
    Malformed(String),
    #[error("unsupported discovery version {0}")]
    UnsupportedVersion(u64),
    #[error("invalid port {0}")]
    InvalidPort(u64),
    #[error("invalid token")]
    InvalidToken,
    #[error("invalid pid {0}")]
    InvalidPid(i64),
    #[error("iMirror process {0} is not running")]
    ProcessNotRunning(i32),
}

#[derive(Deserialize)]
struct RawDiscovery {
    version: u64,
    port: u64,
    token: String,
    pid: i64,
}

/// Parses and validates the discovery file's JSON. Does not check that the process is alive.
pub fn parse_discovery(bytes: &[u8]) -> Result<Discovery, DiscoveryError> {
    let raw: RawDiscovery =
        serde_json::from_slice(bytes).map_err(|err| DiscoveryError::Malformed(err.to_string()))?;
    if raw.version != SUPPORTED_DISCOVERY_VERSION {
        return Err(DiscoveryError::UnsupportedVersion(raw.version));
    }
    let port = u16::try_from(raw.port)
        .ok()
        .filter(|port| *port != 0)
        .ok_or(DiscoveryError::InvalidPort(raw.port))?;
    if raw.token.len() != TOKEN_HEX_LEN || !raw.token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DiscoveryError::InvalidToken);
    }
    let pid = i32::try_from(raw.pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or(DiscoveryError::InvalidPid(raw.pid))?;
    Ok(Discovery {
        port,
        token: raw.token,
        pid,
    })
}

fn discovery_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join("Library/Application Support/iMirror/embed.json"))
}

/// Reads and validates `embed.json`, rejecting files another user could have planted and files
/// whose process has exited.
pub fn read_discovery() -> Result<Discovery, DiscoveryError> {
    let path = discovery_path().ok_or(DiscoveryError::NoHomeDirectory)?;
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(DiscoveryError::Missing);
        }
        Err(err) => return Err(DiscoveryError::Unreadable(err.to_string())),
    };
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    if metadata.uid() != uid || metadata.mode() & 0o022 != 0 {
        return Err(DiscoveryError::UnsafePermissions);
    }
    let bytes = std::fs::read(&path).map_err(|err| DiscoveryError::Unreadable(err.to_string()))?;
    let discovery = parse_discovery(&bytes)?;
    if !is_process_alive(discovery.pid) {
        return Err(DiscoveryError::ProcessNotRunning(discovery.pid));
    }
    Ok(discovery)
}

fn is_process_alive(pid: i32) -> bool {
    // SAFETY: signal 0 performs only the existence and permission check.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("iMirror is not installed: {0}")]
    NotInstalled(String),
    #[error("failed to run `open`: {0}")]
    Spawn(#[from] std::io::Error),
}

/// Launches iMirror via LaunchServices. `embed` starts it hidden as an accessory app.
pub async fn launch(embed: bool) -> Result<(), LaunchError> {
    let mut command = Command::new("/usr/bin/open");
    if embed {
        command.args(["-g", "-b", BUNDLE_ID, "--args", "--embed"]);
    } else {
        command.args(["-b", BUNDLE_ID]);
    }
    let output = command.output().await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(LaunchError::NotInstalled(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlPath {
    #[default]
    None,
    Wda,
    Coredevice,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Whether a phone frame is present.
    pub connected: bool,
    pub width: u32,
    pub height: u32,
    pub control: ControlPath,
    pub control_ready: bool,
    pub frame_seq: u64,
}

/// A body for `POST /v1/input`. Coordinates are normalized to the frame.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum InputEvent {
    Tap {
        x: f32,
        y: f32,
    },
    Drag {
        points: Vec<[f32; 2]>,
        #[serde(rename = "durationMs")]
        duration_ms: u32,
        flick: bool,
    },
    /// `dx`/`dy` are fractions of the frame; `dy > 0` means the finger moves up.
    Scroll {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    Text {
        text: String,
    },
    Home,
}

#[derive(Serialize)]
struct EmbedRequest {
    active: bool,
}

/// A JPEG frame decoded into Warp's raw RGBA image encoding.
pub struct DecodedFrame {
    pub seq: u64,
    pub size: Vector2I,
    /// RGBA pixels prefixed with Warp's `warp-img:` header, ready for the asset cache.
    pub bytes: Vec<u8>,
}

pub enum FrameResponse {
    Frame(DecodedFrame),
    Unchanged,
}

#[derive(Debug, PartialEq, Eq)]
pub enum InputOutcome {
    Accepted,
    /// 409: no input path is ready, or the frame geometry is changing. Transient.
    NotReady,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected status {0}")]
    Status(reqwest::StatusCode),
    #[error("frame response is missing a valid X-Frame-Seq header")]
    MissingFrameSeq,
    #[error("iMirror has no frame yet")]
    NoFrame,
    #[error("failed to decode frame: {0}")]
    Decode(String),
}

/// An authenticated connection to one running iMirror server.
pub struct Connection {
    discovery: Discovery,
    client: reqwest::Client,
}

impl Connection {
    pub fn new(discovery: Discovery) -> Result<Self, ClientError> {
        // Loopback only: never route through a system or environment proxy.
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()?;
        Ok(Self { discovery, client })
    }

    pub fn pid(&self) -> i32 {
        self.discovery.pid
    }

    fn url(&self, path_and_query: &str) -> String {
        format!("http://127.0.0.1:{}{path_and_query}", self.discovery.port)
    }

    pub async fn status(&self) -> Result<Status, ClientError> {
        Compat::new(async {
            let response = self
                .client
                .get(self.url("/v1/status"))
                .bearer_auth(&self.discovery.token)
                .send()
                .await?;
            if !response.status().is_success() {
                return Err(ClientError::Status(response.status()));
            }
            Ok(response.json::<Status>().await?)
        })
        .await
    }

    /// Fetches the newest frame, decoding it on the calling (background) thread.
    pub async fn frame(
        &self,
        after: Option<u64>,
        max_width: u32,
    ) -> Result<FrameResponse, ClientError> {
        let query = match after {
            Some(after) => format!("/v1/frame?after={after}&maxWidth={max_width}"),
            None => format!("/v1/frame?maxWidth={max_width}"),
        };
        let fetched = Compat::new(async {
            let response = self
                .client
                .get(self.url(&query))
                .bearer_auth(&self.discovery.token)
                .send()
                .await?;
            match response.status() {
                reqwest::StatusCode::NO_CONTENT => return Ok(None),
                status if !status.is_success() => return Err(ClientError::Status(status)),
                _ => {}
            }
            let seq = response
                .headers()
                .get(FRAME_SEQ_HEADER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok())
                .ok_or(ClientError::MissingFrameSeq)?;
            Ok(Some((seq, response.bytes().await?)))
        })
        .await?;

        let Some((seq, jpeg)) = fetched else {
            return Ok(FrameResponse::Unchanged);
        };
        decode_frame(seq, &jpeg).map(FrameResponse::Frame)
    }

    /// Fetches the newest frame at full size as PNG, for the clipboard.
    pub async fn screenshot_png(&self) -> Result<Vec<u8>, ClientError> {
        let jpeg = Compat::new(async {
            let response = self
                .client
                .get(self.url("/v1/frame"))
                .bearer_auth(&self.discovery.token)
                .send()
                .await?;
            match response.status() {
                reqwest::StatusCode::NO_CONTENT => Err(ClientError::NoFrame),
                status if !status.is_success() => Err(ClientError::Status(status)),
                _ => Ok(response.bytes().await?),
            }
        })
        .await?;
        jpeg_to_png(&jpeg)
    }

    pub async fn send_input(&self, event: &InputEvent) -> Result<InputOutcome, ClientError> {
        let body = serde_json::to_vec(event).map_err(|err| ClientError::Decode(err.to_string()))?;
        self.post_json("/v1/input", body).await
    }

    pub async fn set_embed_active(&self, active: bool) -> Result<(), ClientError> {
        let body = serde_json::to_vec(&EmbedRequest { active })
            .map_err(|err| ClientError::Decode(err.to_string()))?;
        match self.post_json("/v1/embed", body).await? {
            InputOutcome::Accepted => Ok(()),
            InputOutcome::NotReady => Err(ClientError::Status(reqwest::StatusCode::CONFLICT)),
        }
    }

    /// Posts a fixed-length JSON body; the server rejects chunked transfer encoding.
    async fn post_json(&self, path: &str, body: Vec<u8>) -> Result<InputOutcome, ClientError> {
        Compat::new(async {
            let response = self
                .client
                .post(self.url(path))
                .bearer_auth(&self.discovery.token)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body)
                .send()
                .await?;
            match response.status() {
                reqwest::StatusCode::CONFLICT => Ok(InputOutcome::NotReady),
                status if status.is_success() => Ok(InputOutcome::Accepted),
                status => Err(ClientError::Status(status)),
            }
        })
        .await
    }
}

/// Re-encodes a JPEG frame as PNG, the format CLI agents read from the macOS clipboard.
fn jpeg_to_png(jpeg: &[u8]) -> Result<Vec<u8>, ClientError> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .map_err(|err| ClientError::Decode(err.to_string()))?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|err| ClientError::Decode(err.to_string()))?;
    Ok(png)
}

fn decode_frame(seq: u64, jpeg: &[u8]) -> Result<DecodedFrame, ClientError> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .map_err(|err| ClientError::Decode(err.to_string()))?
        .into_rgba8();
    let (width, height) = image.dimensions();
    let bytes = CustomImageHeader::prepend_custom_header(
        image.into_raw(),
        width,
        height,
        CustomImageFormat::Rgba,
    )
    .map_err(|err| ClientError::Decode(format!("{err:?}")))?;
    Ok(DecodedFrame {
        seq,
        size: Vector2I::new(width as i32, height as i32),
        bytes,
    })
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
