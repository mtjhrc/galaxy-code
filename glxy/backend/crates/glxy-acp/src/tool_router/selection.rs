//! Select executor tools against the active model for both discovery and dispatch.
use std::collections::HashMap;

use glxy::config::Config;
use glxy::config::ConfigError;
use rmcp::model::Tool;
use serde::Deserialize;

use super::Routes;
use super::ToolRouter;

type Overrides = HashMap<String, bool>;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ToolSelection {
    default: Overrides,
    providers: HashMap<String, ProviderSelection>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ProviderSelection {
    default: Overrides,
    models: HashMap<String, Overrides>,
}

impl ToolSelection {
    pub(crate) fn load(config: &Config) -> Result<Self, String> {
        match config.get_param::<serde_json::Value>("tool_profiles") {
            Ok(_) => {
                return Err(
                    "tool_profiles was removed. Configure individual tools under tools.default."
                        .into(),
                )
            }
            Err(ConfigError::NotFound(_)) => {}
            Err(err) => return Err(err.to_string()),
        }
        let selection = match config.get_param::<Self>("tools") {
            Ok(selection) => selection,
            Err(ConfigError::NotFound(_)) => return Ok(Self::default()),
            Err(err) => return Err(format!("invalid tools: {err}")),
        };
        selection.validate()?;
        Ok(selection)
    }

    fn validate(&self) -> Result<(), String> {
        let routes = Routes::default();
        let mut known = routes.tools();
        known.extend(super::catalog::build_tools(&routes));
        let layers = std::iter::once(&self.default).chain(
            self.providers
                .values()
                .flat_map(|p| std::iter::once(&p.default).chain(p.models.values())),
        );
        for key in layers.flat_map(HashMap::keys) {
            // These tools are present only when the corresponding resource is available.
            if matches!(
                key.as_str(),
                "connect_mcp"
                    | "disconnect_mcp"
                    | "disconnect_executor"
                    | "transfer"
                    | "close_editor"
            ) || known.iter().any(|t| t.name.as_ref() == key)
                || key
                    .strip_prefix("mcp_")
                    .and_then(|s| s.split_once("__"))
                    .is_some_and(|(alias, tool)| !alias.is_empty() && !tool.is_empty())
            {
                continue;
            }
            return Err(format!("unknown executor tool {key:?} in tools"));
        }
        Ok(())
    }

    fn enabled(&self, provider: &str, model: &str, tool: &str) -> bool {
        self.providers
            .get(provider)
            .and_then(|p| {
                p.models
                    .get(model)
                    .and_then(|m| m.get(tool))
                    .or_else(|| p.default.get(tool))
            })
            .or_else(|| self.default.get(tool))
            .copied()
            .unwrap_or(true)
    }
}

impl ToolRouter {
    pub(super) async fn available_tools(&self) -> Result<Vec<Tool>, rmcp::ServiceError> {
        let mut tools = self.connections.routes.read().await.tools();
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
        let model = provider.get_model_config();
        tools.retain(|tool| {
            self.selection
                .enabled(provider.get_name(), &model.model_name, &tool.name)
        });
        Ok(tools)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    #[test]
    fn overrides_inherit_each_tool_independently() {
        let config: ToolSelection = serde_json::from_value(json!({
            "default":{"edit":false,"connect_executor":false},
            "providers":{"test":{"default":{"edit":true,"transfer":false},"models":{"raw/model.v1":{"edit":false,"mcp_lab__lookup":false}}}}
        })).unwrap();
        config.validate().unwrap();
        let enabled = |provider, model| {
            [
                "shell",
                "edit",
                "connect_executor",
                "transfer",
                "mcp_lab__lookup",
            ]
            .map(|tool| config.enabled(provider, model, tool))
        };
        assert_eq!(
            enabled("test", "raw/model.v1"),
            [true, false, false, false, false]
        );
        assert_eq!(
            enabled("test", "raw/model"),
            [true, true, false, false, true]
        );
        assert_eq!(
            enabled("other", "raw/model.v1"),
            [true, false, false, true, true]
        );
    }

    #[test]
    fn reject_unknown_tools_and_invalid_settings() {
        let config: ToolSelection = serde_json::from_value(
            json!({"providers":{"test":{"models":{"test":{"shlel":false}}}}}),
        )
        .unwrap();
        assert!(config.validate().is_err());
        assert!(
            serde_json::from_value::<ToolSelection>(json!({"default":{"shell":"false"}})).is_err()
        );
        assert!(serde_json::from_value::<ToolSelection>(json!({"shell":false})).is_err());
    }
}
