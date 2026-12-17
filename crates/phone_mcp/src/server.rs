//! The MCP tool surface.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::capture::to_jpeg;
use crate::run::{RunRequest, RunStatus, StepLog, run};
use crate::steps::parse_steps;
use crate::wda::{Button, Find, HttpTransport, Transport, Wda, WdaError};
use crate::{PhoneMcpConfig, SERVER_NAME};

const DEFAULT_MAX_STEPS: usize = 30;
const DEFAULT_TIMEOUT_S: u64 = 120;

const INSTRUCTIONS: &str = "Drives a real iPhone through WebDriverAgent. For a check or a UI \
    review, call phone_run directly with a list of steps written from the app's code, not by \
    exploring. phone_run checks the phone itself and answers needs_setup when WebDriverAgent is \
    down or the phone is locked; use phone_status only to diagnose a failure. The other tools \
    do one action each.";

const PHONE_RUN_DESCRIPTION: &str = "Run a list of steps on the phone in one call and report how \
    it went. Write the steps from the app's code, naming the exact labels on screen, and start \
    from open_url or terminate then launch so the starting screen is known. You can skip those \
    when the previous phone_run left the app on the screen this check starts from; each launch \
    costs about a second. Put the whole check in one phone_run rather than several calls. Add \
    {\"screenshot\": true} after each screen for a UI review; the paths are returned. Steps: \
    {\"open_url\": url}, {\"launch\": bundle_id}, {\"terminate\": bundle_id}, \
    {\"tap\": text}, {\"type\": text}, {\"key\": \"return\" or \"delete\"}, {\"home\": true}, \
    {\"back\": true}, {\"swipe\": \"up\"/\"down\"/\"left\"/\"right\"}, {\"wait_for\": text, \
    \"timeout_s\": n}, {\"screenshot\": true}. Taps and return keys that look irreversible (send, \
    delete, pay) stop with needs_confirmation unless the step has \"confirm\": true; set it \
    only when the user asked for that action. The result is JSON with status (done, stuck, \
    failed, needs_setup, needs_confirmation) and a final screenshot. Read the JSON status first, and look at the \
    attached screenshot only when the status is not done or the check is about how the screen \
    looks.";

/// An MCP server that drives an iPhone.
#[derive(Clone)]
pub struct PhoneMcpServer {
    config: PhoneMcpConfig,
    wda: Arc<Wda<Arc<dyn Transport>>>,
    // Tool calls that touch the phone run one at a time, since interleaved WDA requests would
    // race each other.
    phone: Arc<Mutex<()>>,
    tool_router: ToolRouter<Self>,
}

impl PhoneMcpServer {
    pub fn new(config: PhoneMcpConfig) -> Self {
        let transport = Arc::new(HttpTransport::new(&config.wda_url));
        Self::with_transport(config, transport)
    }

    pub(crate) fn with_transport(config: PhoneMcpConfig, transport: Arc<dyn Transport>) -> Self {
        Self {
            config,
            wda: Arc::new(Wda::new(transport)),
            phone: Arc::new(Mutex::new(())),
            tool_router: Self::phone_tool_router(),
        }
    }

    /// Runs one phone action and answers "ok", or the failure as a tool error.
    async fn act(
        &self,
        action: impl Future<Output = Result<(), WdaError>>,
    ) -> Result<CallToolResult, ErrorData> {
        let _phone = self.phone.lock().await;
        Ok(match action.await {
            Ok(()) => text_result("ok"),
            Err(error) => error_result(error.to_string()),
        })
    }
}

fn text_result(text: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn error_result(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

fn jpeg_block(jpeg: &[u8]) -> ContentBlock {
    ContentBlock::image(STANDARD.encode(jpeg), "image/jpeg")
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RunArgs {
    /// What the run checks, in a few words. Names the folder that holds the run's screenshots.
    goal: String,
    /// The steps to run in order, e.g. [{"open_url": "myapp://home"}, {"tap": "Settings"},
    /// {"screenshot": true}].
    steps: Vec<Value>,
    /// The most steps to accept. Defaults to 30.
    max_steps: Option<usize>,
    /// How long the whole run may take, in seconds. Defaults to 120.
    timeout_s: Option<u64>,
    /// Whether to read the visible text of the final screen, which takes a few seconds. Defaults
    /// to false.
    include_text: Option<bool>,
    /// Whether to return the full-resolution PNG of the final screen even when the run succeeds.
    /// Defaults to false.
    full_screenshot: Option<bool>,
}

/// The JSON text phone_run answers with.
#[derive(Serialize)]
struct RunReport<'a> {
    #[serde(flatten)]
    status: &'a RunStatus,
    steps: &'a [StepLog],
    screenshots: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    total_ms: u64,
    capture_ms: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FindArgs {
    /// The text to look for in an element's label, name, or value.
    text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TapArgs {
    /// X coordinate in points.
    x: f64,
    /// Y coordinate in points.
    y: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TypeArgs {
    /// The text to type into the focused field.
    text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct OpenUrlArgs {
    /// The URL or deep link to open.
    url: String,
}

#[tool_router(router = phone_tool_router)]
impl PhoneMcpServer {
    #[tool(description = PHONE_RUN_DESCRIPTION)]
    async fn phone_run(
        &self,
        Parameters(args): Parameters<RunArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let max_steps = args.max_steps.unwrap_or(DEFAULT_MAX_STEPS);
        let timeout_s = args.timeout_s.unwrap_or(DEFAULT_TIMEOUT_S);
        if max_steps == 0 {
            return Ok(error_result("max_steps must be at least 1"));
        }
        if timeout_s == 0 {
            return Ok(error_result("timeout_s must be at least 1"));
        }
        let steps = match parse_steps(&args.steps) {
            Ok(steps) => steps,
            Err(message) => return Ok(error_result(format!("Invalid steps: {message}"))),
        };
        if steps.len() > max_steps {
            return Ok(error_result(format!(
                "too many steps: {} > {max_steps}",
                steps.len()
            )));
        }
        let request = RunRequest {
            goal: args.goal,
            steps,
            timeout: Duration::from_secs(timeout_s),
            include_text: args.include_text.unwrap_or(false),
            full_screenshot: args.full_screenshot.unwrap_or(false),
        };

        let result = {
            let _phone = self.phone.lock().await;
            run(
                &self.wda,
                request,
                self.config.settle,
                &self.config.runs_dir,
            )
            .await
        };

        let report = RunReport {
            status: &result.status,
            steps: &result.steps,
            screenshots: result
                .screenshots
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            text: result.text.as_deref(),
            total_ms: result.total_ms,
            capture_ms: result.capture_ms,
        };
        let report = serde_json::to_string(&report).map_err(|error| {
            ErrorData::internal_error(format!("Cannot encode the run report: {error}"), None)
        })?;

        let mut content = vec![ContentBlock::text(report)];
        if let Some(jpeg) = &result.final_jpeg {
            content.push(jpeg_block(jpeg));
        }
        if let Some(png) = &result.final_png {
            content.push(ContentBlock::image(STANDARD.encode(png), "image/png"));
        }
        Ok(CallToolResult::success(content))
    }

    #[tool(
        description = "Report whether WebDriverAgent is reachable and ready, its session id, and \
                       whether the phone is locked. Never fails when the phone is unreachable. \
                       phone_run already does this check, so call phone_status only to \
                       diagnose.",
        annotations(read_only_hint = true)
    )]
    async fn phone_status(&self) -> Result<CallToolResult, ErrorData> {
        let _phone = self.phone.lock().await;
        let mut report = json!({
            "wda_url": self.config.wda_url,
            "reachable": false,
            "ready": false,
            "session_id": null,
            "locked": null,
        });
        match self.wda.status().await {
            Ok(status) => {
                report["reachable"] = json!(true);
                report["ready"] = json!(status.ready);
                report["session_id"] = json!(status.session_id);
                match self.wda.locked().await {
                    Ok(locked) => report["locked"] = json!(locked),
                    Err(error) => report["error"] = json!(error.to_string()),
                }
            }
            Err(error) => {
                report["reachable"] = json!(!matches!(error, WdaError::Unreachable(_)));
                report["error"] = json!(error.to_string());
            }
        }
        Ok(text_result(report.to_string()))
    }

    #[tool(
        description = "Capture the phone's screen as a JPEG.",
        annotations(read_only_hint = true)
    )]
    async fn phone_screenshot(&self) -> Result<CallToolResult, ErrorData> {
        let _phone = self.phone.lock().await;
        let png = match self.wda.screenshot_png().await {
            Ok(png) => png,
            Err(error) => return Ok(error_result(error.to_string())),
        };
        Ok(match to_jpeg(&png) {
            Ok(jpeg) => CallToolResult::success(vec![jpeg_block(&jpeg)]),
            Err(error) => error_result(format!("Cannot encode the screenshot: {error}")),
        })
    }

    #[tool(
        description = "Check whether text is on screen. Answers \"found\", \"not found\", or \
                       \"ambiguous\" with the labels of the several elements that match.",
        annotations(read_only_hint = true)
    )]
    async fn phone_find(
        &self,
        Parameters(args): Parameters<FindArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let _phone = self.phone.lock().await;
        Ok(match self.wda.find(&args.text).await {
            Ok(Find::One(_)) => text_result("found"),
            Ok(Find::None) => text_result("not found"),
            Ok(Find::Ambiguous(labels)) => text_result(format!("ambiguous: {}", labels.join(", "))),
            Err(error) => error_result(error.to_string()),
        })
    }

    #[tool(description = "Tap a point on the screen, in points.")]
    async fn phone_tap(
        &self,
        Parameters(args): Parameters<TapArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.act(self.wda.tap(args.x, args.y)).await
    }

    #[tool(description = "Type text into the focused field.")]
    async fn phone_type(
        &self,
        Parameters(args): Parameters<TypeArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.act(self.wda.type_text(&args.text)).await
    }

    #[tool(description = "Go to the home screen.")]
    async fn phone_home(&self) -> Result<CallToolResult, ErrorData> {
        self.act(self.wda.press(Button::Home)).await
    }

    #[tool(description = "Open a URL or deep link on the phone.")]
    async fn phone_open_url(
        &self,
        Parameters(args): Parameters<OpenUrlArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.act(self.wda.open_url(&args.url)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for PhoneMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
