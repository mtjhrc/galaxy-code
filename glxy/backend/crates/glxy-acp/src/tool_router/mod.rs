pub(crate) mod backend;
pub mod config;
pub(crate) mod fs_router;
pub(crate) mod params;
pub mod registry;
pub(crate) mod working_dir;

use std::sync::Arc;

use agent_client_protocol::v1::schema::Diff;
use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::v1::schema::SessionNotification;
use agent_client_protocol::v1::schema::SessionUpdate;
use agent_client_protocol::v1::schema::ToolCallContent;
use agent_client_protocol::v1::schema::ToolCallId;
use agent_client_protocol::v1::schema::ToolCallLocation;
use agent_client_protocol::v1::schema::ToolCallUpdate;
use agent_client_protocol::v1::schema::ToolCallUpdateFields;
use agent_client_protocol::v1::schema::ToolKind;
use agent_client_protocol::Client;
use agent_client_protocol::ConnectionTo;
use async_trait::async_trait;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use glxy::agents::mcp_client::Error as McpError;
use glxy::agents::mcp_client::McpClientTrait;
use glxy::agents::ToolCallContext;
use params::parse_args;
use params::string_replace;
use params::CwdParams;
use params::FileEditParams;
use params::FileWriteParams;
use params::ShellParams;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::Implementation;
use rmcp::model::InitializeResult;
use rmcp::model::JsonObject;
use rmcp::model::ListToolsResult;
use rmcp::model::ServerCapabilities;
use rmcp::model::Tool;
use rmcp::model::ToolAnnotations;
use schemars::schema_for;
use schemars::JsonSchema;
use serde::Deserialize;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::error;

use galaxy_code_acp_protocol::FsGetMetadataParams;
use galaxy_code_executor_protocol::AnalyzeParams;
use galaxy_code_executor_protocol::ListAgentsParams;
use galaxy_code_executor_protocol::ListSkillsParams;

use crate::tools::AcpAwareToolMeta;
use backend::RpcToolBackend;
use backend::ToolBackend;
use backend::ToolBackendError;
use registry::ExecutorRegistry;
use working_dir::WorkingDirs;

/// Extension name under which the ToolRouter is registered in the agent.
pub(crate) const EXTENSION_NAME: &str = "executor-tools";

/// Routes executor tools through the registry captured at session setup.
/// Changes to the server registry only reach newly initialized sessions.
pub(crate) struct ToolRouter {
    registry: Arc<RwLock<ExecutorRegistry>>,
    cx: ConnectionTo<Client>,
    session_id: SessionId,
    info: InitializeResult,
    working_dirs: WorkingDirs,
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
            working_dirs: WorkingDirs::default(),
        }
    }

    /// Resolves a tool path against `executor`'s working directory.
    async fn resolve_path(
        &self,
        executor: &str,
        ctx: &ToolCallContext,
        path: &str,
    ) -> Result<std::path::PathBuf, CallToolResult> {
        let base = self
            .working_dirs
            .get(executor, ctx.working_dir.as_deref())
            .await
            .map_err(error_result)?;
        Ok(working_dir::resolve(&base, path))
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
        Tool::new(
            "cwd".to_string(),
            format!(
                "Show the working directory, or change it for the rest of the session. \
                 Shell commands run there, and relative paths resolve against it.{executor_suffix}"
            ),
            tool_schema::<CwdParams>(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Working Directory".to_string()),
            Some(true),
            Some(false),
            Some(true),
            Some(false),
        )),
        Tool::new(
            "analyze".to_string(),
            format!(
                "Analyze code structure using tree-sitter AST parsing. \
                 Three auto-selected modes: \
                 1) Directory path → structure overview (file tree with LOC/function/class counts). \
                 2) File path → semantic details (functions, classes, imports, call counts). \
                 3) Any path + focus parameter → symbol call graph (incoming/outgoing chains).{executor_suffix}"
            ),
            serde_json::json!({
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string", "description": "File or directory path to analyze" },
                    "focus": { "type": "string", "description": "Symbol name to focus on (triggers call graph mode)" },
                    "max_depth": { "type": "integer", "description": "Directory recursion depth limit (default 3, 0=unlimited)" },
                    "follow_depth": { "type": "integer", "description": "Call graph traversal depth (default 2)" },
                    "force": { "type": "boolean", "description": "Allow large outputs without size warning" },
                    "executor": { "type": "string", "description": "Name of the executor to use" }
                }
            })
            .as_object()
            .unwrap()
            .clone(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Analyze".to_string()),
            Some(true),
            Some(false),
            Some(true),
            Some(false),
        )),
        Tool::new(
            "list_skills".to_string(),
            format!(
                "Discover available skill instruction files (SKILL.md) from the working directory \
                 and global skill directories. Returns skill names, descriptions, and content.{executor_suffix}"
            ),
            serde_json::json!({
                "type": "object",
                "required": ["working_dir"],
                "properties": {
                    "working_dir": { "type": "string", "description": "Working directory to search for skills" },
                    "executor": { "type": "string", "description": "Name of the executor to use" }
                }
            })
            .as_object()
            .unwrap()
            .clone(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("List Skills".to_string()),
            Some(true),
            Some(false),
            Some(true),
            Some(false),
        )),
        Tool::new(
            "list_agents".to_string(),
            format!(
                "Discover available agent and recipe definitions from the working directory \
                 and global agent directories. Returns agent names, descriptions, and content.{executor_suffix}"
            ),
            serde_json::json!({
                "type": "object",
                "required": ["working_dir"],
                "properties": {
                    "working_dir": { "type": "string", "description": "Working directory to search for agents and recipes" },
                    "executor": { "type": "string", "description": "Name of the executor to use" }
                }
            })
            .as_object()
            .unwrap()
            .clone(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("List Agents".to_string()),
            Some(true),
            Some(false),
            Some(true),
            Some(false),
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
                let workdir = params.workdir.as_deref().unwrap_or(".");
                let cwd = match self.resolve_path(&handle.name, ctx, workdir).await {
                    Ok(cwd) => cwd,
                    Err(result) => return Ok(result),
                };
                self.update_tool_call(ctx, ToolCallUpdateFields::new().kind(ToolKind::Execute));
                executor_backend
                    .exec_shell(params, cwd, ctx)
                    .await
                    .unwrap_or_else(backend_error_result)
            }

            "cwd" => {
                let params: CwdParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(format!("Error: {e}"))),
                };
                let path = params.path.as_deref().unwrap_or(".");
                let dir = match self.resolve_path(&handle.name, ctx, path).await {
                    Ok(dir) => dir,
                    Err(result) => return Ok(result),
                };
                let abs_dir = match to_absolute(&dir) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(e)),
                };
                // Check the directory on the executor, whose filesystem it names.
                match handle
                    .client
                    .fs_get_metadata(FsGetMetadataParams { path: abs_dir })
                    .await
                {
                    Ok(metadata) if metadata.is_directory => {
                        if params.path.is_some() {
                            self.working_dirs.set(&handle.name, dir.clone()).await;
                        }
                        CallToolResult::success(vec![Content::text(format!(
                            "Working directory of executor `{}`: {}",
                            handle.name,
                            dir.display()
                        ))
                        .with_priority(0.0)])
                    }
                    Ok(_) => error_result(format!("Not a directory: {}", dir.display())),
                    Err(e) => error_result(format!("Cannot use {}: {e}", dir.display())),
                }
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
                let path = match self.resolve_path(&handle.name, ctx, &params.path).await {
                    Ok(path) => path,
                    Err(result) => return Ok(result),
                };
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
                let path = match self.resolve_path(&handle.name, ctx, &params.path).await {
                    Ok(path) => path,
                    Err(result) => return Ok(result),
                };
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
                let path = match self.resolve_path(&handle.name, ctx, &params.path).await {
                    Ok(path) => path,
                    Err(result) => return Ok(result),
                };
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

            "analyze" => {
                #[derive(Debug, serde::Deserialize)]
                struct AnalyzeToolParams {
                    path: String,
                    #[serde(default)]
                    focus: Option<String>,
                    #[serde(default = "default_max_depth")]
                    max_depth: u32,
                    #[serde(default = "default_follow_depth")]
                    follow_depth: u32,
                    #[serde(default)]
                    force: bool,
                    #[allow(dead_code)]
                    executor: Option<String>,
                }
                fn default_max_depth() -> u32 {
                    3
                }
                fn default_follow_depth() -> u32 {
                    2
                }
                let params: AnalyzeToolParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(format!("Error: {e}"))),
                };
                let path = match self.resolve_path(&handle.name, ctx, &params.path).await {
                    Ok(path) => path,
                    Err(result) => return Ok(result),
                };
                let rpc_params = AnalyzeParams {
                    path,
                    focus: params.focus,
                    max_depth: params.max_depth,
                    follow_depth: params.follow_depth,
                    force: params.force,
                };
                match handle.client.analyze(rpc_params).await {
                    Ok(resp) if resp.is_error => {
                        CallToolResult::error(vec![Content::text(resp.content).with_priority(0.0)])
                    }
                    Ok(resp) => {
                        CallToolResult::success(
                            vec![Content::text(resp.content).with_priority(0.0)],
                        )
                    }
                    Err(e) => error_result(format!("Executor analyze error: {e}")),
                }
            }

            "list_skills" => {
                match handle.client.list_skills(ListSkillsParams {}).await {
                    Ok(resp) if resp.skills.is_empty() => CallToolResult::success(vec![
                        Content::text("No skills found.").with_priority(0.0),
                    ]),
                    Ok(resp) => {
                        let mut output = String::from("Available skills:\n");
                        for skill in &resp.skills {
                            output.push_str(&format!(
                                "\n## {} ({})\n{}\n\n### Content\n\n{}\n",
                                skill.name,
                                if skill.builtin {
                                    "built-in"
                                } else {
                                    "filesystem"
                                },
                                skill.description,
                                skill.content
                            ));
                        }
                        CallToolResult::success(vec![Content::text(output).with_priority(0.0)])
                    }
                    Err(e) => error_result(format!("Executor list_skills error: {e}")),
                }
            }

            "list_agents" => {
                match handle.client.list_agents(ListAgentsParams {}).await {
                    Ok(resp) if resp.agents.is_empty() => CallToolResult::success(vec![
                        Content::text("No agents or recipes found.").with_priority(0.0),
                    ]),
                    Ok(resp) => {
                        // The response is JSON-serialized for machine consumption by
                        // platform extensions (e.g. summon) that need structured data,
                        // and human-readable for the LLM.
                        let json_data = serde_json::to_string(&resp.agents)
                            .unwrap_or_else(|_| "[]".to_string());
                        let mut human_output = String::from("Available agents and recipes:\n");
                        for agent in &resp.agents {
                            human_output.push_str(&format!(
                                "\n## {} ({})\n{}\n",
                                agent.name, agent.kind, agent.description
                            ));
                            if !agent.content.is_empty() {
                                human_output.push_str(&format!("\n{}\n", agent.content));
                            }
                        }
                        // Embed JSON in a trailing comment block for machine parsing.
                        let output = format!("{human_output}\n<!--AGENTS_JSON:{json_data}-->");
                        CallToolResult::success(vec![Content::text(output).with_priority(0.0)])
                    }
                    Err(e) => error_result(format!("Executor list_agents error: {e}")),
                }
            }

            _ => error_result(format!("Unknown tool: {name}")),
        };

        Ok(result)
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }

    async fn get_moim(&self, _session_id: &str) -> Option<String> {
        self.working_dirs.describe().await
    }
}
