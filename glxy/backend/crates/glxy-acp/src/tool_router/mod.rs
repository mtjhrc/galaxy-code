pub(crate) mod backend;
mod catalog;
mod config;
mod connections;
mod discovery;
mod dynamic_mcp;
mod files;
mod forwarding;
pub(crate) mod fs_router;
mod jobs;
pub(crate) mod params;
mod permissions;
mod registry;
pub(crate) mod selection;
mod team;
mod transfer;
mod view_image;
pub(crate) mod working_dir;

use std::sync::Arc;

use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::v1::schema::SessionNotification;
use agent_client_protocol::v1::schema::SessionUpdate;
use agent_client_protocol::v1::schema::ToolCallId;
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
use params::ShellParams;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::Implementation;
use rmcp::model::InitializeResult;
use rmcp::model::JsonObject;
use rmcp::model::ListToolsResult;
use rmcp::model::ServerCapabilities;
use schemars::schema_for;
use schemars::JsonSchema;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::error;

use galaxy_code_executor_protocol::AnalyzeParams;
use galaxy_code_executor_protocol::ListAgentsParams;
use galaxy_code_executor_protocol::ListSkillsParams;

use connections::Connections;
use connections::Routes;
use connections::Target;

/// Extension name under which the ToolRouter is registered in the agent.
pub(crate) use glxy::agents::extension_manager::deferred::DISCOVERY_ROUTER as EXTENSION_NAME;

/// Routes calls to this session’s live attachments.
pub(crate) struct ToolRouter {
    broker: Option<Arc<crate::server::broker::Broker>>,
    activity: Option<Arc<crate::server::activity::Activity>>,
    connections: Arc<Connections>,
    root: std::path::PathBuf,
    acp_backend: Option<Arc<backend::AcpFsBackend>>,
    selection: selection::ToolSelection,
    cx: ConnectionTo<Client>,
    session_id: SessionId,
    info: InitializeResult,
}

impl ToolRouter {
    pub fn new(
        acp_backend: Option<Arc<backend::AcpFsBackend>>,
        root: std::path::PathBuf,
        manager: std::sync::Weak<glxy::agents::ExtensionManager>,
        selection: selection::ToolSelection,
        cx: ConnectionTo<Client>,
        session_id: SessionId,
    ) -> Self {
        let info = InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(EXTENSION_NAME, "1.0.0").with_title("Developer"));
        let connections = Arc::new(Connections {
            observers: Arc::new(std::sync::Mutex::new(vec![manager.clone()])),
            routes: Arc::new(RwLock::new(Routes::default())),
            manager,
            shutdown: CancellationToken::new(),
        });
        Self {
            broker: None,
            activity: None,
            root,
            acp_backend,
            connections,
            selection,
            cx,
            session_id,
            info,
        }
    }

    /// Resolves a tool path against `executor`'s working directory.
    fn resolve_path(
        &self,
        cwd: &std::path::Path,
        path: &str,
    ) -> anyhow::Result<std::path::PathBuf> {
        if path.starts_with("editor:") {
            anyhow::bail!("editor paths are restricted to file tools");
        }
        Ok(working_dir::resolve(cwd, path))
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

fn error_result(msg: impl std::fmt::Display) -> CallToolResult {
    CallToolResult::error(vec![Content::text(msg.to_string()).with_priority(0.0)])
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

// ---------------------------------------------------------------------------
// McpClientTrait implementation
// ---------------------------------------------------------------------------

#[async_trait]
impl McpClientTrait for ToolRouter {
    async fn deferred_tools(
        &self,
    ) -> Result<Vec<glxy::agents::extension_manager::deferred::DeferredTool>, McpError> {
        use glxy::agents::extension_manager::deferred::DeferredTool;
        self.refresh_mcp_tools().await;
        let enabled = self.model_filter().await?;
        let routes = self.connections.routes.read().await;
        let mut tools = Vec::new();
        for mcp in routes
            .mcps
            .values()
            .filter(|m| m.current() && !m.peer.is_transport_closed())
        {
            let instructions: Option<Arc<str>> = mcp
                .peer
                .peer_info()
                .and_then(|i| i.instructions.as_deref())
                .map(Arc::from);
            for source in mcp.tools.values().filter(|t| enabled(&t.name)) {
                let mut tool = source.clone();
                tool.name = format!("{EXTENSION_NAME}__{}", source.name).into();
                tools.push(DeferredTool {
                    tool,
                    instructions: instructions.clone(),
                });
            }
        }
        Ok(tools)
    }

    fn handles_tool_approval(&self) -> bool {
        true
    }

    async fn list_tools(
        &self,
        _session_id: &str,
        _next_cursor: Option<String>,
        _cancellation_token: CancellationToken,
    ) -> Result<ListToolsResult, McpError> {
        let tools = self.available_tools().await?;
        Ok(ListToolsResult {
            tools,
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        ctx: &ToolCallContext,
        name: &str,
        arguments: Option<JsonObject>,
        cancel_token: CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        if name.starts_with("mcp_") {
            return Ok(self
                .mcp_tool(ctx, name, arguments, cancel_token)
                .await
                .unwrap_or_else(|err| error_result(format!("{err:#}"))));
        }
        if !self
            .available_tools()
            .await?
            .iter()
            .any(|tool| tool.name.as_ref() == name)
        {
            return Ok(error_result(format!(
                "Tool {name} is unavailable for this model or session"
            )));
        }
        if matches!(name, "spawn_agent" | "send_message" | "list_peers") {
            return Ok(match self.team_call(name, arguments).await {
                Ok(value) => CallToolResult::success(vec![Content::text(value.to_string())]),
                Err(err) => error_result(format!("{err:#}")),
            });
        }
        if name == "search_tools" {
            return Ok(self
                .search_tools(ctx, arguments)
                .await
                .unwrap_or_else(|err| error_result(format!("{err:#}"))));
        }
        if name == "call_tool" {
            return Ok(error_result("Invalid or unavailable deferred MCP tool. Use search_tools for current names and schemas."));
        }
        if matches!(name, "list_mcp" | "connect_mcp" | "disconnect_mcp") {
            return Ok(self
                .mcp_tool(ctx, name, arguments, cancel_token)
                .await
                .unwrap_or_else(|err| error_result(format!("{err:#}"))));
        }
        if matches!(
            name,
            "connect_executor" | "disconnect_executor" | "list_executors"
        ) {
            return Ok(tokio::select! {
                _ = cancel_token.cancelled() => error_result("connection request cancelled"),
                result = self.connection_call(ctx, name, arguments) => match result {
                    Ok(value) => CallToolResult::success(vec![Content::text(value.to_string())]),
                    Err(err) => error_result(format!("{err:#}")),
                }
            });
        }
        if name == "transfer" {
            return Ok(match self.transfer(ctx, arguments, cancel_token).await {
                Ok(value) => CallToolResult::success(vec![Content::text(value.to_string())]),
                Err(err) => error_result(format!("{err:#}")),
            });
        }
        let target = {
            let routes = self.connections.routes.read().await;
            let target = match arguments
                .as_ref()
                .and_then(|a| a.get("executor"))
                .and_then(|v| v.as_str())
            {
                Some(id) => routes.get(id),
                // The built-in summon extension discovers agents internally.
                None if name == "list_agents" && ctx.tool_call_request_id.is_none() => {
                    routes.targets.first().cloned()
                }
                None => {
                    return Ok(error_result(
                        "An explicit executor ID is required. Call list_executors.",
                    ))
                }
            };
            let Some(target) = target else {
                return Ok(error_result("Unknown executor ID. Call list_executors."));
            };
            target
        };
        let cwd = match self
            .authorize(
                ctx,
                &target,
                name,
                serde_json::Value::Object(arguments.clone().unwrap_or_default()),
                &cancel_token,
            )
            .await
        {
            Ok(cwd) => cwd,
            Err(err) => return Ok(error_result(err)),
        };
        let handle = &target.handle;
        let had_editor = target.jobs.has_editor();
        let result = match name {
            "cd" => {
                let args: working_dir::Change = match parse_args(arguments) {
                    Ok(args) => args,
                    Err(err) => return Ok(error_result(err)),
                };
                let changed = tokio::select! {
                    biased;
                    _ = cancel_token.cancelled() => return Ok(error_result("cd cancelled")),
                    result = self.change_dir(&target, &cwd, &args.path) => result,
                };
                match changed {
                    Ok(path) => CallToolResult::success(vec![Content::text(
                        serde_json::json!({"executor":target.id,"cwd":path}).to_string(),
                    )]),
                    Err(err) => error_result(err),
                }
            }
            "shell" => {
                let params: ShellParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(e)),
                };
                let cwd = match self.resolve_path(&cwd, params.workdir.as_deref().unwrap_or(".")) {
                    Ok(path) => path,
                    Err(err) => return Ok(error_result(err)),
                };
                self.update_tool_call(ctx, ToolCallUpdateFields::new().kind(ToolKind::Execute));
                target
                    .jobs
                    .start(&handle.client, params, cwd, ctx, cancel_token)
                    .await
                    .unwrap_or_else(error_result)
            }
            "process_read" | "process_write" | "process_stop" | "close_editor" => {
                // Serialize closing a draft with read-modify-write file operations.
                let _guard = if name == "close_editor" {
                    Some(target.file_lock.lock().await)
                } else {
                    None
                };
                target
                    .jobs
                    .call(name, arguments, ctx, cancel_token)
                    .await
                    .unwrap_or_else(error_result)
            }
            "view_image" => {
                self.update_tool_call(ctx, ToolCallUpdateFields::new().kind(ToolKind::Read));
                tokio::select! {
                    _=cancel_token.cancelled()=>error_result("Image read cancelled"),
                    result=self.view_image(&target,&cwd,arguments)=>result.unwrap_or_else(error_result),
                }
            }
            "read" | "write" | "edit" | "apply_patch" => self
                .file_call(&target, &cwd, name, arguments, ctx)
                .await
                .unwrap_or_else(error_result),
            "list_files" | "search" => {
                use galaxy_code_executor_protocol::inspect::Inspect;
                let params: params::InspectParams = match parse_args(arguments) {
                    Ok(p) => p,
                    Err(e) => return Ok(error_result(e)),
                };
                let path = match self.resolve_path(&cwd, params.path.as_deref().unwrap_or(".")) {
                    Ok(path) => path,
                    Err(err) => return Ok(error_result(err)),
                };
                let request = if name == "search" {
                    let Some(query) = params.query else {
                        return Ok(error_result("search requires a query"));
                    };
                    Inspect::Search { path, query }
                } else {
                    Inspect::ListFiles { path }
                };
                match handle.client.inspect(request).await {
                    Ok(response) => CallToolResult::success(vec![Content::text(
                        serde_json::json!(response).to_string(),
                    )]),
                    Err(e) => error_result(e),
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
                let path = match self.resolve_path(&cwd, &params.path) {
                    Ok(path) => path,
                    Err(err) => return Ok(error_result(err)),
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
                        Content::text("No agents found.").with_priority(0.0),
                    ]),
                    Ok(resp) => {
                        // The response is JSON-serialized for machine consumption by
                        // platform extensions (e.g. summon) that need structured data,
                        // and human-readable for the LLM.
                        let json_data = match serde_json::to_string(&resp.agents) {
                            Ok(data) => data,
                            Err(err) => return Ok(error_result(err)),
                        };
                        let mut human_output = String::from("Available agents:\n");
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

        if had_editor != target.jobs.has_editor() {
            self.connections.refresh().await;
        }
        Ok(result)
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }

    async fn get_moim(&self, _session_id: &str) -> Option<String> {
        let inventory = self.connections.routes.read().await.inventory();
        Some(format!("Executors: {inventory}"))
    }
}
