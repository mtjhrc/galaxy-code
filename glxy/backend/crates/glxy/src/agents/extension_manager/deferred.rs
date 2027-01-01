//! Keep deferred MCP definitions out of provider requests. Resolve calls against
//! the live catalog before inspection, preserving the original call in history.
use super::get_tool_owner;
use super::set_tool_owner;
use super::ExtensionManager;
use crate::agents::reply_parts::is_tool_visible_to_model;
use crate::config::permission::PermissionLevel;
use crate::config::permission::PermissionManager;
use crate::conversation::message::Message;
use crate::conversation::message::ToolRequest;
use anyhow::Result;
use rmcp::model::CallToolRequestParams;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::JsonObject;
use rmcp::model::Tool;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

pub const DISCOVERY_ROUTER: &str = "executor-tools";
pub const CODE_ONLY: &str = "glxy_code_only";

pub(super) fn code_only(tool: &Tool) -> bool {
    tool.meta.as_ref().is_some_and(|meta| {
        meta.0.get(CODE_ONLY).and_then(serde_json::Value::as_bool) == Some(true)
    }) && get_tool_owner(tool).as_deref() == Some(DISCOVERY_ROUTER)
}

pub const CALL_TOOL: &str = "call_tool";

pub struct DeferredTool {
    pub tool: Tool,
    pub instructions: Option<Arc<str>>,
}

impl DeferredTool {
    /// Match every term of a lowercased discovery query.
    pub fn matches(&self, query: &str) -> bool {
        let text = format!(
            "{} {}",
            self.tool.name,
            self.tool.description.as_deref().unwrap_or_default()
        )
        .to_lowercase();
        query.split_whitespace().all(|term| text.contains(term))
    }

    pub fn definition(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.tool.name,
            "description": self.tool.description,
            "inputSchema": self.tool.input_schema,
            "instructions": self.instructions.as_deref()
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invocation {
    name: String,
    arguments: JsonObject,
}

impl ExtensionManager {
    pub(crate) async fn code_only_tools(&self, session_id: &str) -> Result<Vec<Tool>> {
        let cached = self.get_all_tools_cached(session_id).await?;
        Ok(cached
            .iter()
            .filter(|tool| code_only(tool))
            .cloned()
            .collect())
    }

    pub async fn deferred_tools(&self, session_id: &str) -> Result<Vec<DeferredTool>> {
        let cached = self.get_all_tools_cached(session_id).await?;
        let extensions = self.extensions.lock().await;
        let instructions: HashMap<_, Option<Arc<str>>> = extensions
            .iter()
            .filter(|(_, ext)| ext.config.is_deferred())
            .map(|(owner, ext)| (owner, ext.get_instructions().map(Arc::from)))
            .collect();
        let mut results = Vec::new();
        for tool in cached.iter().filter(|t| is_tool_visible_to_model(t)) {
            let Some(owner) = get_tool_owner(tool) else {
                continue;
            };
            let Some(instructions) = instructions.get(&owner) else {
                continue;
            };
            results.push(DeferredTool {
                tool: tool.clone(),
                instructions: instructions.clone(),
            });
        }
        let router = extensions
            .get(DISCOVERY_ROUTER)
            .map(super::Extension::get_client);
        drop(extensions);
        if let Some(router) = router {
            results.extend(router.deferred_tools().await?.into_iter().map(|mut entry| {
                set_tool_owner(&mut entry.tool, DISCOVERY_ROUTER);
                entry
            }));
        }
        results.sort_by(|a, b| a.tool.name.cmp(&b.tool.name));
        Ok(results)
    }

    /// Only the execution copy is rewritten. Provider history must keep the original
    /// wrapper name, arguments, call ID and provider metadata.
    pub(crate) async fn resolve_deferred_calls(
        &self,
        session_id: &str,
        requests: &[ToolRequest],
        responses: &mut HashMap<String, Message>,
        permissions: &PermissionManager,
    ) -> Result<Vec<ToolRequest>> {
        let cached = self.get_all_tools_cached(session_id).await?;
        let deferred = self.deferred_tools(session_id).await?;
        let mut resolved = Vec::with_capacity(requests.len());
        for request in requests {
            let Ok(call) = &request.tool_call else {
                resolved.push(request.clone());
                continue;
            };
            if call.name != CALL_TOOL {
                let script_only = cached
                    .iter()
                    .any(|tool| tool.name == call.name && code_only(tool));
                if script_only
                    || deferred
                        .iter()
                        .any(|entry| entry.tool.name.as_ref() == call.name.as_ref())
                {
                    responses
                        .get_mut(&request.id)
                        .ok_or_else(|| anyhow::anyhow!("Missing response for {}", request.id))?
                        .add_tool_response_with_metadata(
                            request.id.clone(),
                            Ok(CallToolResult::error(vec![Content::text(if script_only {
                                "Use await call(name, arguments) inside code for this tool."
                            } else {
                                "Use search_tools and call_tool for deferred MCP tools."
                            })])),
                            request.metadata.as_ref(),
                        );
                    continue;
                }
                resolved.push(request.clone());
                continue;
            }

            // Invalid calls stay wrapped and reach the router's error path.
            let mut execution = request.clone();
            if permissions.get_user_permission(CALL_TOOL) != Some(PermissionLevel::NeverAllow)
                && cached.iter().any(|tool| tool.name == CALL_TOOL)
            {
                let invocation = call.arguments.as_ref().and_then(|args| {
                    serde_json::from_value::<Invocation>(serde_json::Value::Object(args.clone()))
                        .ok()
                });
                if let Some(invocation) = invocation {
                    if let Some(entry) = deferred
                        .iter()
                        .find(|entry| entry.tool.name.as_ref() == invocation.name.as_str())
                    {
                        execution.tool_call = Ok(CallToolRequestParams::new(invocation.name)
                            .with_arguments(invocation.arguments));
                        execution.tool_meta = entry
                            .tool
                            .meta
                            .clone()
                            .map(|meta| serde_json::Value::Object(meta.0));
                    }
                }
            }
            resolved.push(execution);
        }
        Ok(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension::Discovery;
    use crate::agents::extension::ExtensionConfig;
    use crate::agents::mcp_client::McpClientTrait;
    use crate::agents::ToolCallContext;
    use crate::agents::ToolNameStyle;
    use crate::conversation::message::MessageContent;
    use pretty_assertions::assert_eq;
    use rmcp::model::InitializeResult;
    use rmcp::model::ListToolsResult;
    use rmcp::ServiceError;
    use tokio_util::sync::CancellationToken;

    struct DeferredClient;

    #[async_trait::async_trait]
    impl McpClientTrait for DeferredClient {
        async fn list_tools(
            &self,
            _session_id: &str,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, ServiceError> {
            Ok(ListToolsResult {
                tools: vec![Tool::new("echo", "Echo text", rmcp::object!({}))],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _ctx: &ToolCallContext,
            _name: &str,
            _arguments: Option<JsonObject>,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, ServiceError> {
            Err(ServiceError::TransportClosed)
        }

        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }
    }

    #[tokio::test]
    async fn direct_deferred_call_is_rejected_before_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ExtensionManager::new_without_provider();
        let config = ExtensionConfig::Stdio {
            discovery: Discovery::Deferred,
            name: "lazy".to_string(),
            description: "deferred test tools".to_string(),
            cmd: "unused".to_string(),
            args: vec![],
            envs: Default::default(),
            env_keys: vec![],
            timeout: None,
            bundled: None,
            available_tools: vec![],
        };
        manager
            .add_client(
                "lazy".to_string(),
                config,
                Arc::new(DeferredClient),
                None,
                None,
                ToolNameStyle::Prefixed,
            )
            .await;

        let deferred = manager.deferred_tools("session").await.unwrap();
        let names: Vec<_> = deferred
            .iter()
            .map(|entry| entry.tool.name.to_string())
            .collect();
        assert_eq!(names, vec!["lazy__echo"]);

        let request = ToolRequest {
            id: "req".to_string(),
            tool_call: Ok(CallToolRequestParams::new("lazy__echo")),
            metadata: None,
            tool_meta: None,
        };
        let mut responses = HashMap::from([("req".to_string(), Message::user())]);
        let permissions = PermissionManager::new(dir.path().to_path_buf());
        let resolved = manager
            .resolve_deferred_calls("session", &[request], &mut responses, &permissions)
            .await
            .unwrap();

        assert!(resolved.is_empty());
        let response = responses["req"]
            .content
            .iter()
            .find_map(MessageContent::as_tool_response)
            .unwrap();
        assert_eq!(
            response.tool_result,
            Ok(CallToolResult::error(vec![Content::text(
                "Use search_tools and call_tool for deferred MCP tools."
            )]))
        );
    }
}
