//! Keep deferred MCP definitions out of provider requests. Resolve calls against
//! the live catalog before inspection, preserving the original call in history.
use super::get_tool_owner;
use super::ExtensionManager;
use crate::agents::reply_parts::is_tool_visible_to_model;
use crate::config::extensions::name_to_key;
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
            if tool
                .name
                .split_once("__")
                .is_some_and(|(prefix, _)| prefix == owner)
            {
                results.push(DeferredTool {
                    tool: tool.clone(),
                    instructions: instructions.clone(),
                });
            }
        }
        let router = extensions
            .get(DISCOVERY_ROUTER)
            .map(super::Extension::get_client);
        drop(extensions);
        if let Some(router) = router {
            results.extend(router.deferred_tools().await?);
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
        const CALL: &str = "executor-tools__call_tool";
        let mut resolved = Vec::with_capacity(requests.len());
        for request in requests {
            let Ok(call) = &request.tool_call else {
                resolved.push(request.clone());
                continue;
            };
            if call.name != CALL {
                if let Some((owner, name)) = call.name.split_once("__") {
                    let owner = name_to_key(owner);
                    if (owner == DISCOVERY_ROUTER && name.starts_with("mcp_"))
                        || self
                            .extensions
                            .lock()
                            .await
                            .get(&owner)
                            .is_some_and(|ext| ext.config.is_deferred())
                    {
                        responses
                            .get_mut(&request.id)
                            .ok_or_else(|| anyhow::anyhow!("Missing response for {}", request.id))?
                            .add_tool_response_with_metadata(
                                request.id.clone(),
                                Ok(CallToolResult::error(vec![Content::text(
                                    "Use search_tools and call_tool for deferred MCP tools.",
                                )])),
                                request.metadata.as_ref(),
                            );
                        continue;
                    }
                }
                resolved.push(request.clone());
                continue;
            }

            // Invalid calls stay wrapped and reach the router's error path.
            let mut execution = request.clone();
            let cached = self.get_all_tools_cached(session_id).await?;
            if permissions.get_user_permission(CALL) != Some(PermissionLevel::NeverAllow)
                && cached.iter().any(|t| t.name == CALL)
            {
                let invocation = call.arguments.as_ref().and_then(|args| {
                    serde_json::from_value::<Invocation>(serde_json::Value::Object(args.clone()))
                        .ok()
                });
                if let Some(invocation) = invocation {
                    let entry = self
                        .deferred_tools(session_id)
                        .await?
                        .into_iter()
                        .find(|entry| entry.tool.name == invocation.name);
                    if let Some(entry) = entry {
                        execution.tool_call = Ok(CallToolRequestParams::new(invocation.name)
                            .with_arguments(invocation.arguments));
                        execution.tool_meta = entry
                            .tool
                            .meta
                            .map(|meta| serde_json::Value::Object(meta.0));
                    }
                }
            }
            resolved.push(execution);
        }
        Ok(resolved)
    }
}
