//! Select executor tools against the active model for both discovery and dispatch.
use glxy::agents::extension_manager::deferred::CODE_ONLY;
use glxy::config::model_settings::ModelSettings;
use glxy::config::model_settings::ToolAccess;
use glxy::config::Config;
use rmcp::model::Tool;

use super::Routes;
use super::ToolRouter;

#[derive(Default)]
pub(crate) struct ToolSelection(ModelSettings);

impl ToolSelection {
    pub(crate) fn load(config: &Config) -> Result<Self, String> {
        let selection = ModelSettings::load(config).map_err(|e| e.to_string())?;
        let mut known = Routes::tools();
        known.extend(super::team::tools());
        for (key, access) in selection.tool_rules() {
            if access == ToolAccess::CodeOnly
                && (matches!(key, "code" | "call_tool") || key.starts_with("mcp_"))
            {
                return Err(format!("Tool {key} cannot be restricted to code"));
            }
            if known.iter().any(|t| t.name.as_ref() == key)
                || key
                    .strip_prefix("mcp_")
                    .and_then(|s| s.split_once("__"))
                    .is_some_and(|(alias, tool)| !alias.is_empty() && !tool.is_empty())
            {
                continue;
            }
            return Err(format!("unknown executor tool {key:?} in tools"));
        }
        Ok(Self(selection))
    }
}

impl ToolRouter {
    pub(super) async fn available_tools(&self) -> Result<Vec<Tool>, rmcp::ServiceError> {
        let mut tools = Routes::tools();
        if let Some(team) = &self.broker {
            tools.extend(super::team::tools());
            if self.session_id.0.as_ref() != team.root {
                tools.retain(|t| {
                    !matches!(
                        t.name.as_ref(),
                        "connect_executor"
                            | "disconnect_executor"
                            | "connect_mcp"
                            | "disconnect_mcp"
                    )
                });
            }
        }
        let access = self.model_filter().await?;
        tools.retain_mut(|tool| match access(&tool.name) {
            ToolAccess::Disabled => false,
            ToolAccess::Direct => true,
            ToolAccess::CodeOnly => {
                tool.meta
                    .get_or_insert_with(Default::default)
                    .0
                    .insert(CODE_ONLY.into(), true.into());
                true
            }
        });
        Ok(tools)
    }

    pub(super) async fn model_filter(
        &self,
    ) -> Result<impl Fn(&str) -> ToolAccess + '_, rmcp::ServiceError> {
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
        let provider_name = provider.get_name().to_owned();
        Ok(move |name: &str| {
            self.selection
                .0
                .tool_access(&provider_name, &model.model_name, name)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    fn load(text: &str) -> Result<ToolSelection, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("backend_config.toml");
        std::fs::write(&path, text).unwrap();
        ToolSelection::load(&Config::new(path, "test").unwrap())
    }

    #[test]
    fn exact_and_prefix_rules_work_across_providers_and_inherit_per_tool() {
        let config = load(
            r#"
[tools]
apply_patch = false
connect_executor = false
[providers.openai.tools]
edit = false
[models."gpt*".tools]
apply_patch = true
edit = false
write = false
[models."gpt-4*".tools]
edit = true
[models."gpt-4.1".tools]
edit = false
mcp_lab__lookup = false
[providers.proxy.models."gpt-4.1".tools]
edit = true
apply_patch = false
"#,
        )
        .unwrap();
        let enabled = |provider, model| {
            [
                "apply_patch",
                "edit",
                "write",
                "mcp_lab__lookup",
                "connect_executor",
                "shell",
            ]
            .map(|tool| config.0.tool_enabled(provider, model, tool))
        };
        assert_eq!(
            enabled("openai", "gpt-4.1"),
            [true, false, false, false, false, true]
        );
        assert_eq!(
            enabled("proxy", "gpt-4.1"),
            [false, true, false, false, false, true]
        );
        assert_eq!(
            enabled("openai", "gpt-4.x"),
            [true, true, false, true, false, true]
        );
        assert_eq!(
            enabled("proxy", "gpt-4.x"),
            [true, true, false, true, false, true]
        );
        assert_eq!(
            enabled("openai", "gpt-other"),
            [true, false, false, true, false, true]
        );
        assert_eq!(
            enabled("proxy", "gpt-other"),
            [true, false, false, true, false, true]
        );
        assert_eq!(
            enabled("proxy", "org/gpt-4.1"),
            [false, true, true, true, false, true]
        );
        assert_eq!(
            enabled("proxy", "GPT-4.1"),
            [false, true, true, true, false, true]
        );
    }

    #[test]
    fn built_in_access_and_user_overrides() {
        use ToolAccess::CodeOnly;
        use ToolAccess::Direct;
        use ToolAccess::Disabled;
        let defaults = load("").unwrap();
        let overrides = load(
            r#"
[tools]
apply_patch = "code"
edit = true
transfer = true
[models."gpt*".tools]
read = "code"
"#,
        )
        .unwrap();
        let modes = |config: &ToolSelection, model| {
            ["read", "apply_patch", "edit", "transfer"]
                .map(|tool| config.0.tool_access("proxy", model, tool))
        };
        assert_eq!(
            modes(&defaults, "gpt-test"),
            [Direct, Direct, Disabled, CodeOnly]
        );
        assert_eq!(
            modes(&defaults, "other"),
            [Direct, Disabled, Direct, CodeOnly]
        );
        assert_eq!(
            modes(&overrides, "gpt-test"),
            [CodeOnly, CodeOnly, Direct, Direct]
        );
    }

    #[test]
    fn reject_unknown_tools_and_invalid_settings() {
        for text in [
            "tools.code = 'code'",
            "tools.call_tool = 'code'",
            "tools.mcp_lab__lookup = 'code'",
            "tools.shell = 'false'",
            "tools.default.shell = false",
            "models.'g*t'.tools.shell = false",
            "models.'test'.tools.shlel = false",
            "models.'test'.temperature = 1",
            "providers.test.models.'t*'.tools.shell = false",
            "providers.test.models.test.tools.shlel = false",
            "providers.test.tools.shlel = false",
        ] {
            assert!(load(text).is_err(), "{text}");
        }
    }
}
