//! Shared view of model discovery, inference overrides and executor tool selection.
use super::Config;
use anyhow::ensure;
use indexmap::IndexMap;
use serde::Deserialize;
use std::collections::HashMap;

use std::sync::LazyLock;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Debug)]
#[serde(try_from = "toml::Value")]
pub enum ToolAccess {
    Direct,
    CodeOnly,
    Disabled,
}

impl TryFrom<toml::Value> for ToolAccess {
    type Error = &'static str;

    fn try_from(value: toml::Value) -> Result<Self, Self::Error> {
        match value {
            toml::Value::Boolean(true) => Ok(Self::Direct),
            toml::Value::Boolean(false) => Ok(Self::Disabled),
            toml::Value::String(mode) if mode == "code" => Ok(Self::CodeOnly),
            _ => Err("expected true, false or 'code'"),
        }
    }
}

type Tools = HashMap<String, ToolAccess>;

static DEFAULTS: LazyLock<ModelSettings> = LazyLock::new(|| {
    toml::from_str(include_str!("tool_defaults.toml")).expect("valid built-in tool settings")
});

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct ModelSettings {
    tools: Tools,
    models: HashMap<String, SharedModel>,
    pub(crate) providers: HashMap<String, ProviderSettings>,
    pub(crate) provider: Option<String>,
    pub(crate) model: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SharedModel {
    tools: Tools,
}

// Endpoint and credential settings are read separately by the provider registry.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct ProviderSettings {
    tools: Tools,
    pub dynamic_models: Option<bool>,
    pub models: IndexMap<String, ModelOverride>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ModelOverride {
    tools: Tools,
    pub context_limit: Option<usize>,
    pub max_tokens: Option<i32>,
    pub temperature: Option<f32>,
    pub request_params: Option<HashMap<String, serde_json::Value>>,
    pub input_token_cost: Option<f64>,
    pub output_token_cost: Option<f64>,
    pub currency: Option<String>,
    pub supports_cache_control: Option<bool>,
}

impl ModelSettings {
    pub fn load(config: &Config) -> anyhow::Result<Self> {
        let values = config.load()?;
        ensure!(
            !values.contains_key("predefined_models"),
            "Move predefined_models to [providers.<id>.models.\"<model>\"]"
        );
        ensure!(
            !values.contains_key("tool_profiles"),
            "Configure individual executor tools under [tools]"
        );
        let settings: Self = values.try_into()?;
        for pattern in settings.models.keys() {
            let prefix = pattern.strip_suffix('*').unwrap_or(pattern);
            ensure!(
                !prefix.trim().is_empty()
                    && !prefix.contains('*')
                    && !prefix.contains(char::is_control),
                "Invalid model rule {pattern:?}. Use an exact ID or a prefix followed by one *"
            );
        }
        for (provider, catalog) in &settings.providers {
            ensure!(!provider.trim().is_empty(), "Empty provider ID");
            for (name, entry) in &catalog.models {
                ensure!(
                    !name.trim().is_empty()
                        && !name.contains(char::is_control)
                        && !name.contains('*'),
                    "Use an exact model ID under providers.{provider}.models"
                );
                ensure!(
                    entry.context_limit != Some(0)
                        && entry.max_tokens.is_none_or(|x| x > 0)
                        && entry.temperature.is_none_or(|x| x.is_finite() && x >= 0.0),
                    "Invalid model settings for {name} on {provider}"
                );
            }
        }
        Ok(settings)
    }

    pub fn tool_rules(&self) -> impl Iterator<Item = (&str, ToolAccess)> {
        std::iter::once(&self.tools)
            .chain(self.models.values().map(|m| &m.tools))
            .chain(
                self.providers.values().flat_map(|p| {
                    std::iter::once(&p.tools).chain(p.models.values().map(|m| &m.tools))
                }),
            )
            .flat_map(HashMap::iter)
            .map(|(name, access)| (name.as_str(), *access))
    }

    /// Resolve each tool independently, so a narrow rule can change just one switch.
    pub fn tool_enabled(&self, provider: &str, model: &str, tool: &str) -> bool {
        self.tool_access(provider, model, tool) != ToolAccess::Disabled
    }

    pub fn tool_access(&self, provider: &str, model: &str, tool: &str) -> ToolAccess {
        self.rule(provider, model, tool)
            .or_else(|| DEFAULTS.rule(provider, model, tool))
            .unwrap_or_else(|| {
                if tool == "view_image"
                    && crate::providers::discovery::image_input(provider, model) != Some(true)
                {
                    ToolAccess::Disabled
                } else {
                    ToolAccess::Direct
                }
            })
    }

    fn rule(&self, provider: &str, model: &str, tool: &str) -> Option<ToolAccess> {
        let provider = self.providers.get(provider);
        provider
            .and_then(|p| p.models.get(model)?.tools.get(tool))
            .or_else(|| self.models.get(model)?.tools.get(tool))
            .or_else(|| {
                self.models
                    .iter()
                    .filter_map(|(pattern, rule)| {
                        let prefix = pattern.strip_suffix('*')?;
                        if !model.starts_with(prefix) {
                            return None;
                        }
                        Some((prefix.len(), rule.tools.get(tool)?))
                    })
                    .max_by_key(|(len, _)| *len)
                    .map(|(_, value)| value)
            })
            .or_else(|| provider?.tools.get(tool))
            .or_else(|| self.tools.get(tool))
            .copied()
    }
}
