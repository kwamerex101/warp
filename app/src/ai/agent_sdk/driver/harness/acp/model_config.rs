//! Configures model and thinking settings through the ACP bridge.
//!
//! Every ACP session selects its model this way, from the settings the adapter advertises at
//! `session/new`; the PTY transport keeps each CLI's own file/environment contract instead.
//! A requested value the adapter does not offer fails the session rather than silently
//! running on the adapter's default.
use anyhow::{Context as _, Result, anyhow};
use cloud_object_models::HarnessModelConfig;

use super::connection::AcpConnection;
use super::protocol::{
    AcpAdvertisedSetting, AcpSetSettingParams, AcpSetSettingResponse,
    METHOD_SESSION_SET_CONFIG_OPTION, NewSessionResponse,
};

/// What to do with a requested value the adapter does not offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnsupportedValue {
    Fail,
    /// Log it and keep the adapter's default.
    Skip,
}

/// Applies requested model and thinking settings, updating the session's advertised settings.
pub(super) async fn configure_model_and_thinking_through_acp(
    connection: &AcpConnection,
    session: &mut NewSessionResponse,
    model_config: Option<&HarnessModelConfig>,
) -> Result<()> {
    configure(connection, session, model_config, UnsupportedValue::Fail).await
}

/// Like [`configure_model_and_thinking_through_acp`], for a model and effort the user saved in
/// settings: a value the adapter no longer offers is skipped with a warning rather than failing
/// the session.
pub(super) async fn configure_saved_model_and_thinking_through_acp(
    connection: &AcpConnection,
    session: &mut NewSessionResponse,
    model_config: Option<&HarnessModelConfig>,
) -> Result<()> {
    configure(connection, session, model_config, UnsupportedValue::Skip).await
}

async fn configure(
    connection: &AcpConnection,
    session: &mut NewSessionResponse,
    model_config: Option<&HarnessModelConfig>,
    unsupported: UnsupportedValue,
) -> Result<()> {
    let Some(config) = model_config else {
        return Ok(());
    };
    // Changing the model can change which thinking levels the adapter offers.
    for (category, value) in [
        (
            "model",
            Some(config.model_id.as_str()).filter(|id| !id.is_empty() && *id != "default"),
        ),
        (
            "thought_level",
            config
                .reasoning_level
                .as_deref()
                .filter(|level| !level.is_empty()),
        ),
    ] {
        let Some(value) = value else {
            continue;
        };
        let Some(setting_id) =
            setting_to_apply(&session.config_options, category, value, unsupported)?
        else {
            continue;
        };
        let response: AcpSetSettingResponse = connection
            .request(
                METHOD_SESSION_SET_CONFIG_OPTION,
                AcpSetSettingParams {
                    session_id: session.session_id.clone(),
                    config_id: setting_id.to_owned(),
                    value: value.to_owned(),
                },
            )
            .await
            .context("Failed to configure ACP session")?;
        session.config_options = response.config_options;
    }
    Ok(())
}

/// The setting to set `value` through, or `None` when the adapter doesn't offer the value and
/// `unsupported` says to skip it.
fn setting_to_apply<'a>(
    settings: &'a [AcpAdvertisedSetting],
    category: &str,
    value: &str,
    unsupported: UnsupportedValue,
) -> Result<Option<&'a str>> {
    match (
        find_supported_setting_id(settings, category, value),
        unsupported,
    ) {
        (Ok(setting_id), _) => Ok(Some(setting_id)),
        (Err(error), UnsupportedValue::Fail) => Err(error),
        (Err(error), UnsupportedValue::Skip) => {
            log::warn!("{error}; using the agent's default");
            Ok(None)
        }
    }
}

/// Finds the adapter's selectable setting ID for a supported category/value pair.
/// Returns an error if no advertised setting accepts the value.
fn find_supported_setting_id<'a>(
    settings: &'a [AcpAdvertisedSetting],
    category: &str,
    value: &str,
) -> Result<&'a str> {
    settings
        .iter()
        .find(|setting| {
            setting.category.as_deref() == Some(category)
                && setting.input_type == "select"
                && setting
                    .choices
                    .iter()
                    .any(|choice| choice.supports_value(value))
        })
        .map(|setting| setting.id.as_str())
        .ok_or_else(|| anyhow!("ACP session does not offer {category} value '{value}'"))
}

#[cfg(test)]
#[path = "model_config_tests.rs"]
mod tests;
