//! Asks Claude's ACP adapter which models and effort levels it offers. The adapter is started,
//! opens a session (which sends no prompt, so nothing is billed), has each model selected in
//! turn to read that model's effort levels, and is stopped.
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use futures::FutureExt as _;
use serde_json::Value;
use warpui::r#async::FutureExt as _;
use warpui::r#async::executor::Background;

use super::connection::{AcpConnection, AgentRequestHandler, RpcError};
use super::local::{claude_adapter_program, connect, initialize_params};
use super::protocol::{
    self, AcpSetSettingParams, InitializeResponse, METHOD_SESSION_SET_CONFIG_OPTION,
    NewSessionParams,
};
use crate::ai::local_agent_models::{EffortOption, ModelCatalog, ModelOption};

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// The adapter's own name for "keep the default", which an empty setting already means.
const ADAPTER_DEFAULT: &str = "default";
const MODEL_CATEGORY: &str = "model";
const EFFORT_CATEGORY: &str = "thought_level";

/// A value an adapter setting offers, with the adapter's label for it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AdvertisedChoice {
    pub value: String,
    pub name: String,
    pub description: String,
}

/// Claude's catalog, read from its adapter on `path_env`.
pub(crate) async fn probe_claude_models(
    path_env: Option<&str>,
    background: &Arc<Background>,
) -> Result<ModelCatalog> {
    let cwd = std::env::temp_dir();
    let agent = connect(claude_adapter_program(), &cwd, path_env, background).await?;
    let handler: AgentRequestHandler = Arc::new(|method, _| {
        futures::future::ready(Err(RpcError::method_not_found(method))).boxed()
    });
    let (connection, notifications) =
        AcpConnection::new(agent.reader, agent.writer, handler, background);
    let catalog = read_catalog(&connection, &cwd.display().to_string())
        .with_timeout(PROBE_TIMEOUT)
        .await
        .unwrap_or_else(|_| {
            Err(anyhow!(
                "the adapter did not answer within {PROBE_TIMEOUT:?}"
            ))
        });
    connection.close().await;
    drop(notifications);
    agent.stop.await;
    catalog
}

async fn read_catalog(connection: &AcpConnection, cwd: &str) -> Result<ModelCatalog> {
    let _: InitializeResponse = connection
        .request(protocol::METHOD_INITIALIZE, initialize_params())
        .await
        .context("initialize failed")?;
    let session: Value = connection
        .request(
            protocol::METHOD_SESSION_NEW,
            NewSessionParams {
                cwd: cwd.to_owned(),
                mcp_servers: Vec::new(),
            },
        )
        .await
        .context("session/new failed")?;
    let session_id = session
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("session/new returned no session id"))?
        .to_owned();
    let config_options = session.get("configOptions").unwrap_or(&Value::Null);
    let Some((model_setting_id, models)) = advertised_choices(config_options, MODEL_CATEGORY)
    else {
        return Ok(ModelCatalog::default());
    };
    let default_efforts = efforts(config_options);

    let mut catalog = ModelCatalog {
        models: Vec::new(),
        default_efforts,
    };
    for model in models
        .into_iter()
        .filter(|model| model.value != ADAPTER_DEFAULT)
    {
        let response: Value = connection
            .request(
                METHOD_SESSION_SET_CONFIG_OPTION,
                AcpSetSettingParams {
                    session_id: session_id.clone(),
                    config_id: model_setting_id.clone(),
                    value: model.value.clone(),
                },
            )
            .await
            .with_context(|| format!("selecting {} failed", model.value))?;
        catalog.models.push(ModelOption {
            efforts: efforts(response.get("configOptions").unwrap_or(&Value::Null)),
            value: model.value,
            label: model.name,
            description: model.description,
        });
    }
    Ok(catalog)
}

/// The effort levels in `config_options`, without the adapter's own default entry.
fn efforts(config_options: &Value) -> Vec<EffortOption> {
    advertised_choices(config_options, EFFORT_CATEGORY)
        .map(|(_, choices)| {
            choices
                .into_iter()
                .filter(|choice| choice.value != ADAPTER_DEFAULT)
                .map(|choice| EffortOption {
                    value: choice.value,
                    label: choice.name,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The id of the select setting in `category` within a `configOptions` array, and the choices
/// it offers (grouped choices flattened).
pub(super) fn advertised_choices(
    config_options: &Value,
    category: &str,
) -> Option<(String, Vec<AdvertisedChoice>)> {
    let setting = config_options.as_array()?.iter().find(|setting| {
        setting.get("category").and_then(Value::as_str) == Some(category)
            && setting.get("type").and_then(Value::as_str) == Some("select")
    })?;
    let id = setting.get("id")?.as_str()?.to_owned();
    let mut choices = Vec::new();
    collect_choices(setting.get("options")?, &mut choices);
    Some((id, choices))
}

fn collect_choices(options: &Value, choices: &mut Vec<AdvertisedChoice>) {
    for option in options.as_array().into_iter().flatten() {
        if let Some(value) = option.get("value").and_then(Value::as_str) {
            let text = |key| {
                option
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            let name = Some(text("name"))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| value.to_owned());
            choices.push(AdvertisedChoice {
                value: value.to_owned(),
                name,
                description: text("description"),
            });
        } else if let Some(nested) = option.get("options") {
            collect_choices(nested, choices);
        }
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
