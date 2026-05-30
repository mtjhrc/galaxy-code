pub(crate) mod backend;
pub mod config;
pub(crate) mod fs_router;
pub mod registry;

use std::sync::Arc;

use async_trait::async_trait;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use goose::agents::mcp_client::Error as McpError;
use goose::agents::mcp_client::McpClientTrait;
use goose::agents::platform_extensions::developer::edit::string_replace;
use goose::agents::platform_extensions::developer::edit::FileEditParams;
use goose::agents::platform_extensions::developer::edit::FileWriteParams;
use goose::agents::platform_extensions::developer::shell::ShellParams;
use goose::agents::platform_extensions::developer::DeveloperClient;
use goose::agents::platform_extensions::developer::EXTENSION_NAME;
use goose::agents::ToolCallContext;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::Implementation;
use rmcp::model::InitializeResult;
use rmcp::model::JsonObject;
use rmcp::model::ListToolsResult;
use rmcp::model::ServerCapabilities;
use rmcp::model::Tool;
use rmcp::model::ToolAnnotations;
use sacp::schema::Diff;
use sacp::schema::SessionId;
use sacp::schema::SessionNotification;
use sacp::schema::SessionUpdate;
use sacp::schema::ToolCallContent;
use sacp::schema::ToolCallId;
use sacp::schema::ToolCallLocation;
use sacp::schema::ToolCallUpdate;
use sacp::schema::ToolCallUpdateFields;
use sacp::schema::ToolKind;
use sacp::Client;
use sacp::ConnectionTo;
use schemars::schema_for;
use schemars::JsonSchema;
use serde::Deserialize;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::error;

use crate::tools::AcpAwareToolMeta;
use backend::RpcToolBackend;
use backend::ToolBackend;
use backend::ToolBackendError;
use registry::ExecutorRegistry;

/// `ToolRouter` is the single `McpClientTrait` implementation used by the
/// session server for all developer tools. It reads from the live
/// `ExecutorRegistry` on every call so hot-plugged executors are immediately
/// visible.
pub(crate) struct ToolRouter {
    registry: Arc<RwLock<ExecutorRegistry>>,
    cx: ConnectionTo<Client>,
    session_id: SessionId,
    info: InitializeResult,
}

impl ToolRouter {
    pub fn new(
        registry: Arc<RwLock<ExecutorRegistry>>,
        cx: ConnectionTo<Client>,
        session_id: SessionId,
    ) -> Self {
        let info = InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(EXTENSION_NAME, "1.0.0").with_title("Developer"));
        Self {
            registry,
            cx,
            session_id,
            info,
        }
    }

    /// Returns a system-prompt extension string describing available executors,
    /// or `None` when no executors are registered.
    pub async fn system_prompt_extension(&self) -> Option<String> {
        let reg = self.registry.read().await;
        if reg.is_empty() {
            return None;
        }
        let names = reg.names();
        if names.len() == 1 {
            Some(format!(
                "## Executor\n\nTool calls run inside the `{}` executor.",
                names[0]
            ))
        } else {
            let default = &names[0];
            let list = names
                .iter()
                .map(|n| format!("- {n}"))
                .collect::<Vec<_>>()
                .join("\n");
            Some(format!(
                "## Executors\n\nTool calls run inside isolated executor environments.\n\n\
                 Available executors:\n{list}\n\n\
                 Pass `executor=\"<name>\"` to any tool to target a specific executor.\n\
                 Default executor: `{default}`."
            ))
        }
    }

    fn update_tool_call(&self, ctx: &ToolCallContext, fields: ToolCallUpdateFields) {
        if let Some(ref req_id) = ctx.tool_call_request_id {
            let _ = self
                .cx
                .send_notification(SessionNotification::new(
                    self.session_id.clone(),
                    SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                        ToolCallId::new(req_id.clone()),
                        fields,
                    )),
                ))
                .inspect_err(|e| error!("error sending tool call update to client: {e}"));
        }
    }
}

// ---------------------------------------------------------------------------
// Optional executor parameter schema
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
struct ExecutorParam {
    /// Name of the executor to use. Omit to use the default executor.
    #[serde(default)]
    executor: Option<String>,
}

fn parse_args<T: serde::de::DeserializeOwned>(arguments: Option<JsonObject>) -> Result<T, String> {
    DeveloperClient::parse_args(arguments)
}

fn error_result(msg: impl std::fmt::Display) -> CallToolResult {
    CallToolResult::error(vec![Content::text(msg.to_string()).with_priority(0.0)])
}

fn backend_error_result(err: ToolBackendError) -> CallToolResult {
    error_result(err)
}

fn resolve_executor_param(arguments: &Option<JsonObject>) -> Option<String> {
    let args = arguments.as_ref()?;
    args.get("executor")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn resolve_path(path_str: &str, working_dir: Option<&std::path::Path>) -> std::path::PathBuf {
    goose::agents::platform_extensions::developer::edit::resolve_path(path_str, working_dir)
}

fn to_absolute(path: &std::path::Path) -> Result<AbsolutePathBuf, String> {
    AbsolutePathBuf::try_from(path).map_err(|e| format!("path is not absolute: {e}"))
}

// ---------------------------------------------------------------------------
// Tool definitions
// ---------------------------------------------------------------------------

fn tool_schema<T: JsonSchema>() -> rmcp::model::JsonObject {
    serde_json::to_value(schema_for!(T))
        .expect("schema serialization should succeed")
        .as_object()
        .expect("schema should serialize to an object")
        .clone()
}

fn build_tools(executor_names: &[String]) -> Vec<Tool> {
    // Build a description suffix listing available executors when there are multiple.
    let executor_suffix = if executor_names.len() > 1 {
        let list = executor_names.join(", ");
        let default = &executor_names[0];
        format!(" Pass `executor` to choose: {list}. Default: {default}.")
    } else {
        String::new()
    };

    vec![
        Tool::new(
            "write".to_string(),
            format!(
                "Create a new file or overwrite an existing file. Creates parent directories if needed.{executor_suffix}"
            ),
            tool_schema::<FileWriteParams>(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Write".to_string()),
            Some(false),
            Some(true),
            Some(false),
            Some(false),
        )),
        Tool::new(
            "edit".to_string(),
            format!(
                "Edit a file by finding and replacing text. The before text must match exactly and uniquely. Use empty after text to delete.{executor_suffix}"
            ),
            tool_schema::<FileEditParams>(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Edit".to_string()),
            Some(false),
            Some(true),
            Some(false),
            Some(false),
        )),
        Tool::new(
            "shell".to_string(),
            format!(
                "Execute a shell command in the executor. Returns stdout and stderr output.{executor_suffix}"
            ),
            tool_schema::<ShellParams>(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Shell".to_string()),
            Some(false),
            Some(true),
            Some(false),
            Some(true),
        )),
    ]
}

// ---------------------------------------------------------------------------
// McpClientTrait implementation
// ---------------------------------------------------------------------------

#[async_trait]
impl McpClientTrait for ToolRouter {
    async fn list_tools(
        &self,
        _session_id: &str,
        _next_cursor: Option<String>,
        _cancellation_token: CancellationToken,
    ) -> Result<ListToolsResult, McpError> {
        let reg = self.registry.read().await;
        if reg.is_empty() {
            return Ok(ListToolsResult {
                tools: Vec::new(),
                next_cursor: None,
                meta: None,
            });
        }
        let names = reg.names();
        Ok(ListToolsResult {
            tools: build_tools(&names),
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        ctx: &ToolCallContext,
        name: &str,
        arguments: Option<JsonObject>,
        _cancel_token: CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        let executor_name = resolve_executor_param(&arguments);

        let handle = {
            let reg = self.registry.read().await;
            match &executor_name {
                None => match reg.default_executor() {
                    Some(h) => h,
                    None => return Ok(error_result("No executors connected")),
                },
                Some(name) => match reg.get(name) {
                    Some(h) => h,
                    None => {
                        let available = reg.names().join(", ");
                        return Ok(error_result(format!(
                            "Unknown executor: {name}. Available: {available}"
                        )));
                    }
                },
            }
        };

        let executor_backend = RpcToolBackend {
            client: handle.client.clone(),
        };

        let result = match name {
            "shell" => {
                let params: ShellParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(format!("Error: {e}"))),
                };
                self.update_tool_call(ctx, ToolCallUpdateFields::new().kind(ToolKind::Execute));
                executor_backend
                    .exec_shell(params, ctx)
                    .await
                    .unwrap_or_else(backend_error_result)
            }

            "read" => {
                // FileReadParams is not re-exported publicly from edit — inline parse.
                #[derive(Debug, Deserialize)]
                struct ReadParams {
                    path: String,
                    line: Option<u32>,
                    limit: Option<u32>,
                    #[allow(dead_code)]
                    executor: Option<String>,
                }
                let params: ReadParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(format!("Error: {e}"))),
                };
                let path = resolve_path(&params.path, ctx.working_dir.as_deref());
                let abs_path = match to_absolute(&path) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(e)),
                };
                match handle
                    .fs_router
                    .fs_read(&executor_backend, &abs_path, params.line, params.limit)
                    .await
                {
                    Ok(content) => {
                        CallToolResult::success(vec![Content::text(content).with_priority(0.0)])
                    }
                    Err(e) => backend_error_result(e),
                }
            }

            "write" => {
                let params: FileWriteParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(format!("Error: {e}"))),
                };
                let path = resolve_path(&params.path, ctx.working_dir.as_deref());
                self.update_tool_call(
                    ctx,
                    ToolCallUpdateFields::new()
                        .kind(ToolKind::Edit)
                        .locations(vec![ToolCallLocation::new(&path)]),
                );
                let abs_path = match to_absolute(&path) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(e)),
                };
                let content = params.content.clone();
                match handle
                    .fs_router
                    .fs_write(&executor_backend, &abs_path, params.content)
                    .await
                {
                    Ok(()) => {
                        self.update_tool_call(
                            ctx,
                            ToolCallUpdateFields::new()
                                .content(vec![ToolCallContent::Diff(Diff::new(&path, &content))]),
                        );
                        let line_count = content.lines().count();
                        CallToolResult::success(vec![Content::text(format!(
                            "Wrote {} ({line_count} lines)",
                            params.path
                        ))
                        .with_priority(0.0)])
                        .with_acp_aware_meta()
                    }
                    Err(e) => backend_error_result(e),
                }
            }

            "edit" => {
                let params: FileEditParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(format!("Error: {e}"))),
                };
                let path = resolve_path(&params.path, ctx.working_dir.as_deref());
                self.update_tool_call(
                    ctx,
                    ToolCallUpdateFields::new()
                        .kind(ToolKind::Edit)
                        .locations(vec![ToolCallLocation::new(&path)]),
                );
                let abs_path = match to_absolute(&path) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(e)),
                };

                // Read and write must use the same backend to avoid split-brain.
                let old_content = match handle
                    .fs_router
                    .fs_read(&executor_backend, &abs_path, None, None)
                    .await
                {
                    Ok(c) => c,
                    Err(e) => {
                        return Ok(error_result(format!("Failed to read {}: {e}", params.path)));
                    }
                };

                let new_content = match string_replace(&old_content, &params.before, &params.after)
                {
                    Ok(c) => c,
                    Err(msg) => return Ok(error_result(msg)),
                };

                match handle
                    .fs_router
                    .fs_write(&executor_backend, &abs_path, new_content.clone())
                    .await
                {
                    Ok(()) => {
                        self.update_tool_call(
                            ctx,
                            ToolCallUpdateFields::new().content(vec![ToolCallContent::Diff(
                                Diff::new(&path, &new_content).old_text(&old_content),
                            )]),
                        );
                        let old_lines = params.before.lines().count();
                        let new_lines = params.after.lines().count();
                        CallToolResult::success(vec![Content::text(format!(
                            "Edited {} ({old_lines} lines -> {new_lines} lines)",
                            params.path
                        ))
                        .with_priority(0.0)])
                        .with_acp_aware_meta()
                    }
                    Err(e) => error_result(format!("Failed to write {}: {e}", params.path)),
                }
            }

            _ => error_result(format!("Unknown tool: {name}")),
        };

        Ok(result)
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }
}
