//! Model-specific executor tool selection. Resolve against the live provider
//! both when publishing schemas and when dispatching a call from history.
use std::collections::HashMap;

use glxy::config::Config;
use glxy::config::ConfigError;
use serde::Deserialize;

use super::ToolRouter;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Profile {
    #[default]
    Compact,
    Terminal,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profiles {
    #[serde(default)]
    default: Profile,
    #[serde(default)]
    providers: HashMap<String, ProviderProfiles>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderProfiles {
    default: Option<Profile>,
    #[serde(default)]
    models: HashMap<String, Profile>,
}

impl Profiles {
    pub(crate) fn load(config: &Config) -> Result<Self, String> {
        match config.get_param("GLXY_TOOL_PROFILES") {
            Ok(profiles) => Ok(profiles),
            Err(ConfigError::NotFound(_)) => Ok(Self::default()),
            Err(err) => Err(format!("invalid GLXY_TOOL_PROFILES: {err}")),
        }
    }

    fn select(&self, provider: &str, model: &str) -> Profile {
        self.providers
            .get(provider)
            .and_then(|p| p.models.get(model).copied().or(p.default))
            .unwrap_or(self.default)
    }
}

impl ToolRouter {
    pub(super) async fn profile(&self) -> Result<Profile, rmcp::ServiceError> {
        let manager = self
            .connections
            .manager
            .upgrade()
            .ok_or(rmcp::ServiceError::TransportClosed)?;
        let provider = manager.get_provider().lock().await;
        let provider = provider.as_ref().ok_or_else(|| {
            rmcp::ServiceError::McpError(rmcp::ErrorData::internal_error(
                "no active provider for tool selection",
                None,
            ))
        })?;
        Ok(self
            .profiles
            .select(provider.get_name(), &provider.get_model_config().model_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn exact_provider_and_model_override_defaults() {
        let profiles: Profiles = serde_json::from_value(serde_json::json!({
            "providers":{"test":{"default":"terminal","models":{"raw/model.v1":"compact"}}}
        }))
        .unwrap();
        assert_eq!(
            [
                profiles.select("test", "raw/model.v1"),
                profiles.select("test", "raw/model"),
                profiles.select("other", "raw/model")
            ],
            [Profile::Compact, Profile::Terminal, Profile::Compact]
        );
        assert!(
            serde_json::from_value::<Profiles>(serde_json::json!({"default":"unknown"})).is_err()
        );
    }
}
