//! The models and effort levels the local agents accept, behind the per-agent Model and Effort
//! selectors of `LocalOnlyNoAccount` builds.
//!
//! Claude's list is what its ACP adapter advertises: a copy taken from the adapter ships as the
//! fallback, and the adapter is asked again once per app run. Codex's list is read from the
//! model cache the Codex CLI keeps.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use warp_features::FeatureFlag;
use warpui::{AppContext, Entity, ModelContext, SingletonEntity};

use crate::settings::LocalAgentBackend;

/// A reasoning effort level an agent accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortOption {
    pub value: String,
    pub label: String,
}

impl EffortOption {
    /// An effort known only by its value, labelled the way the agents label theirs.
    pub fn from_value(value: &str) -> Self {
        let label = match value {
            "minimal" => "Minimal".to_owned(),
            "low" => "Low".to_owned(),
            "medium" => "Medium".to_owned(),
            "high" => "High".to_owned(),
            "xhigh" => "Extra high".to_owned(),
            "max" => "Max".to_owned(),
            "ultra" => "Ultra".to_owned(),
            other => other.to_owned(),
        };
        Self {
            value: value.to_owned(),
            label,
        }
    }
}

/// A model an agent accepts, with the effort levels it takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOption {
    pub value: String,
    pub label: String,
    pub description: String,
    pub efforts: Vec<EffortOption>,
}

/// Everything an agent offers for its Model and Effort selectors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCatalog {
    pub models: Vec<ModelOption>,
    /// The efforts the agent's own default model takes.
    pub default_efforts: Vec<EffortOption>,
}

/// A saved model and effort, cut down to what the agent offers. `None` leaves the agent's
/// default in place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelSelection {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl ModelCatalog {
    pub fn model(&self, value: &str) -> Option<&ModelOption> {
        self.models.iter().find(|model| model.value == value)
    }

    /// The efforts `model` takes. An empty or unknown model is the agent's default.
    pub fn efforts_for(&self, model: &str) -> &[EffortOption] {
        self.model(model)
            .map_or(&self.default_efforts, |model| &model.efforts)
    }

    pub fn is_effort_valid(&self, model: &str, effort: &str) -> bool {
        self.efforts_for(model)
            .iter()
            .any(|option| option.value == effort)
    }

    /// The saved `model` and `effort`, with a value the agent no longer offers dropped (and
    /// logged) so a conversation starts on the agent's default instead of failing.
    pub fn resolve(&self, model: &str, effort: &str) -> ModelSelection {
        let model = match model {
            "" => None,
            model if self.model(model).is_some() => Some(model.to_owned()),
            model => {
                log::warn!("Saved local agent model {model:?} is unavailable; using the default");
                None
            }
        };
        let effort = match effort {
            "" => None,
            effort if self.is_effort_valid(model.as_deref().unwrap_or_default(), effort) => {
                Some(effort.to_owned())
            }
            effort => {
                log::warn!(
                    "Saved local agent effort {effort:?} is unavailable for {model:?}; using the \
                     default"
                );
                None
            }
        };
        ModelSelection { model, effort }
    }
}

/// Claude's adapter list, as `claude-agent-acp` 0.117.0 advertised it. The adapter's own
/// `default` entries are left out: an empty setting already means the default.
pub fn claude_fallback_catalog() -> ModelCatalog {
    let all = ["low", "medium", "high", "xhigh", "max"];
    let without_xhigh = ["low", "medium", "high", "max"];
    let model = |value: &str, label: &str, description: &str, efforts: &[&str]| ModelOption {
        value: value.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        efforts: efforts
            .iter()
            .map(|effort| EffortOption::from_value(effort))
            .collect(),
    };
    const EVERYDAY: &str = "Best for everyday, complex tasks";
    const HARDEST: &str = "Most capable for your hardest and longest-running tasks";
    const ROUTINE: &str = "Efficient for routine tasks";
    const QUICK: &str = "Fastest for quick answers";
    ModelCatalog {
        models: vec![
            model("opus", "Opus 5.5", EVERYDAY, &all),
            model("fable", "Fable 5.2", HARDEST, &all),
            model("sonnet", "Sonnet 5.5", ROUTINE, &all),
            model("haiku", "Haiku 5.5", QUICK, &all),
            model("claude-fable-5-1", "Fable 5.1", HARDEST, &all),
            model("claude-haiku-4-5-20251001", "Haiku 4.5", QUICK, &[]),
            model("claude-sonnet-5", "Sonnet 5", ROUTINE, &all),
            model("claude-opus-5", "Opus 5", EVERYDAY, &all),
            model("claude-fable-5", "Fable 5", HARDEST, &all),
            model("claude-opus-4-8", "Opus 4.8", EVERYDAY, &all),
            model("claude-opus-4-7", "Opus 4.7", EVERYDAY, &all),
            model("claude-opus-4-6", "Opus 4.6", EVERYDAY, &without_xhigh),
            model("claude-sonnet-4-6", "Sonnet 4.6", ROUTINE, &without_xhigh),
        ],
        default_efforts: all
            .iter()
            .map(|effort| EffortOption::from_value(effort))
            .collect(),
    }
}

#[derive(Deserialize)]
struct CodexModelsCache {
    models: Vec<CodexCachedModel>,
}

#[derive(Deserialize)]
struct CodexCachedModel {
    slug: String,
    display_name: Option<String>,
    #[serde(default)]
    description: String,
    /// `list` for models the Codex picker shows; internal ones are `hide`.
    visibility: Option<String>,
    #[serde(default)]
    priority: i64,
    #[serde(default)]
    supported_reasoning_levels: Vec<CodexReasoningLevel>,
}

#[derive(Deserialize)]
struct CodexReasoningLevel {
    effort: String,
}

/// The models in Codex's `models_cache.json` that its picker lists, in its order. The default
/// model's efforts are those of `default_model` (Codex's configured `model`), or of the first
/// listed model.
pub fn parse_codex_models_cache(
    json: &str,
    default_model: Option<&str>,
) -> anyhow::Result<ModelCatalog> {
    let mut cached: CodexModelsCache = serde_json::from_str(json)?;
    cached.models.sort_by_key(|model| model.priority);
    let models: Vec<ModelOption> = cached
        .models
        .into_iter()
        .filter(|model| model.visibility.as_deref() == Some("list"))
        .map(|model| ModelOption {
            label: model.display_name.unwrap_or_else(|| model.slug.clone()),
            value: model.slug,
            description: model.description.trim_end_matches('.').to_owned(),
            efforts: model
                .supported_reasoning_levels
                .iter()
                .map(|level| EffortOption::from_value(&level.effort))
                .collect(),
        })
        .collect();
    let default_efforts = default_model
        .and_then(|slug| models.iter().find(|model| model.value == slug))
        .or_else(|| models.first())
        .map(|model| model.efforts.clone())
        .unwrap_or_default();
    Ok(ModelCatalog {
        models,
        default_efforts,
    })
}

/// The `model` key of Codex's `config.toml`.
fn parse_codex_default_model(config_toml: &str) -> Option<String> {
    let config: toml::Table = config_toml.parse().ok()?;
    config.get("model")?.as_str().map(str::to_owned)
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
}

/// Codex's catalog read from `codex_home`, or an empty one when Codex has not cached its list.
pub fn load_codex_catalog_from(codex_home: &Path) -> ModelCatalog {
    let default_model = std::fs::read_to_string(codex_home.join("config.toml"))
        .ok()
        .and_then(|config| parse_codex_default_model(&config));
    match std::fs::read_to_string(codex_home.join("models_cache.json")) {
        Ok(json) => {
            parse_codex_models_cache(&json, default_model.as_deref()).unwrap_or_else(|error| {
                log::warn!("Could not read Codex's model cache: {error:#}");
                ModelCatalog::default()
            })
        }
        Err(error) => {
            log::debug!("No Codex model cache: {error}");
            ModelCatalog::default()
        }
    }
}

/// Codex's catalog from its home directory. Reads files, so call it off the main thread.
pub fn load_codex_catalog() -> ModelCatalog {
    codex_home()
        .map(|home| load_codex_catalog_from(&home))
        .unwrap_or_default()
}

/// The catalogs the settings page shows, refreshed when it opens.
pub struct LocalAgentModels {
    claude: ModelCatalog,
    codex: ModelCatalog,
    claude_refresh_started: bool,
}

impl Entity for LocalAgentModels {
    type Event = ();
}

impl SingletonEntity for LocalAgentModels {}

impl LocalAgentModels {
    pub fn ensure_registered(app: &mut AppContext) {
        if FeatureFlag::LocalOnlyNoAccount.is_enabled() && !app.has_singleton_model::<Self>() {
            app.add_singleton_model(|_| Self {
                claude: claude_fallback_catalog(),
                codex: ModelCatalog::default(),
                claude_refresh_started: false,
            });
        }
    }

    pub fn catalog(&self, backend: LocalAgentBackend) -> &ModelCatalog {
        match backend {
            LocalAgentBackend::Claude => &self.claude,
            LocalAgentBackend::Codex => &self.codex,
        }
    }

    /// Rereads Codex's cache, and asks Claude's adapter for its list once per app run.
    pub fn refresh(&mut self, ctx: &mut ModelContext<Self>) {
        ctx.spawn(async { load_codex_catalog() }, |me, codex, ctx| {
            me.codex = codex;
            ctx.notify();
        });
        if !self.claude_refresh_started {
            self.claude_refresh_started = true;
            self.refresh_claude(ctx);
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn refresh_claude(&mut self, ctx: &mut ModelContext<Self>) {
        use crate::ai::agent_sdk::driver::harness::acp::probe_claude_models;

        let path_future = interactive_path_env(ctx);
        let background = ctx.background_executor();
        ctx.spawn(
            async move {
                let path_env = path_future.await;
                probe_claude_models(path_env.as_deref(), &background).await
            },
            |me, probed, ctx| match probed {
                Ok(catalog) if !catalog.models.is_empty() => {
                    me.claude = catalog;
                    ctx.notify();
                }
                Ok(_) => log::debug!("Claude's adapter advertised no models; keeping the list"),
                Err(error) => {
                    log::debug!("Could not ask Claude's adapter for its models: {error:#}")
                }
            },
        );
    }

    #[cfg(target_family = "wasm")]
    fn refresh_claude(&mut self, _ctx: &mut ModelContext<Self>) {}
}

#[cfg(not(target_family = "wasm"))]
fn interactive_path_env(
    ctx: &mut ModelContext<LocalAgentModels>,
) -> futures::future::BoxFuture<'static, Option<String>> {
    #[cfg(feature = "local_tty")]
    {
        crate::terminal::local_shell::LocalShellState::interactive_path_env_var(ctx)
    }
    #[cfg(not(feature = "local_tty"))]
    {
        let _ = ctx;
        futures::FutureExt::boxed(futures::future::ready(None))
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
