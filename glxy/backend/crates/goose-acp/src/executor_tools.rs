use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::ExecServerError;
use galaxy_code_executor_protocol::ExecParams;
use galaxy_code_executor_protocol::ProcessId;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use goose::agents::mcp_client::Error as McpError;
use goose::agents::mcp_client::McpClientTrait;
use goose::agents::platform_extensions::developer::edit::resolve_path;
use goose::agents::platform_extensions::developer::edit::string_replace;
use goose::agents::platform_extensions::developer::edit::FileEditParams;
use goose::agents::platform_extensions::developer::edit::FileWriteParams;
use goose::agents::platform_extensions::developer::shell::ShellParams;
use goose::agents::platform_extensions::developer::DeveloperClient;
use rmcp::model::CallToolResult;
use rmcp::model::Content as RmcpContent;
use rmcp::model::JsonObject;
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
use tokio_util::sync::CancellationToken;

use crate::tools::AcpAwareToolMeta;

const READ_POLL_WAIT_MS: u64 = 200;

pub(crate) struct ExecutorTools {
    pub(crate) inner: Arc<dyn McpClientTrait>,
    pub(crate) executor: ExecServerClient,
    pub(crate) cx: ConnectionTo<Client>,
    pub(crate) session_id: SessionId,
}

fn error_result(msg: impl std::fmt::Display) -> CallToolResult {
    CallToolResult::error(vec![RmcpContent::text(msg.to_string()).with_priority(0.0)])
}

fn fail(action: &str, path: &str, err: impl std::fmt::Display) -> CallToolResult {
    error_result(format!("Failed to {action} {path}: {err}"))
}

fn parse_args<T: serde::de::DeserializeOwned>(arguments: Option<JsonObject>) -> Result<T, String> {
    DeveloperClient::parse_args(arguments).map_err(|e| format!("Error: {e}"))
}

impl ExecutorTools {
    fn update_tool_call(&self, ctx: &goose::agents::ToolCallContext, fields: ToolCallUpdateFields) {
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
                .inspect_err(|e| tracing::error!("error updating tool call with client: {e}"));
        }
    }

    async fn executor_shell(
        &self,
        arguments: Option<JsonObject>,
        ctx: &goose::agents::ToolCallContext,
    ) -> Result<CallToolResult, McpError> {
        let params: ShellParams = match parse_args(arguments) {
            Ok(p) => p,
            Err(e) => return Ok(error_result(e)),
        };
        self.update_tool_call(ctx, ToolCallUpdateFields::new().kind(ToolKind::Execute));

        let process_id = ProcessId::new(format!("shell-{}", uuid::Uuid::now_v7()));

        let exec_result = self
            .executor
            .exec(ExecParams {
                process_id: process_id.clone(),
                argv: shell_argv(&params.command),
                cwd: std::path::PathBuf::from("/"),
                env: default_executor_env(),
                tty: false,
                arg0: None,
            })
            .await;

        if let Err(err) = exec_result {
            return Ok(error_result(format!("Failed to start command: {err}")));
        }

        let session = match self.executor.register_session(&process_id).await {
            Ok(s) => s,
            Err(err) => return Ok(error_result(format!("Failed to register session: {err}"))),
        };

        let result = self
            .poll_process_output(&session, ctx, params.timeout_secs)
            .await;

        session.unregister().await;
        result
    }

    async fn poll_process_output(
        &self,
        session: &galaxy_code_executor_client::Session,
        ctx: &goose::agents::ToolCallContext,
        timeout_secs: Option<u64>,
    ) -> Result<CallToolResult, McpError> {
        let mut output = String::new();
        let mut exit_code: Option<i32> = None;
        let mut after_seq: Option<u64> = None;
        let mut timed_out = false;

        let deadline =
            timeout_secs.map(|secs| tokio::time::Instant::now() + Duration::from_secs(secs));

        loop {
            if let Some(dl) = deadline {
                if tokio::time::Instant::now() >= dl {
                    timed_out = true;
                    let _ = session.terminate().await;
                    break;
                }
            }

            let response = match session.read(after_seq, None, Some(READ_POLL_WAIT_MS)).await {
                Ok(r) => r,
                Err(ExecServerError::Closed) => break,
                Err(err) => return Ok(error_result(format!("Executor read error: {err}"))),
            };

            for chunk in &response.chunks {
                let text = String::from_utf8_lossy(&chunk.chunk.0);
                output.push_str(&text);
                if let Some(ref stream) = ctx.output_stream {
                    let _ = stream.send(text.into_owned());
                }
                after_seq = Some(chunk.seq);
            }

            if response.exited {
                exit_code = response.exit_code;
            }

            if response.closed {
                break;
            }

            if let Some(ref failure) = response.failure {
                return Ok(error_result(format!("Executor failure: {failure}")));
            }

            if response.chunks.is_empty() {
                after_seq = response.next_seq.checked_sub(1).or(after_seq);
            }
        }

        if timed_out {
            output.push_str(&format!(
                "\n\nCommand timed out after {} seconds",
                timeout_secs.unwrap_or(0)
            ));
        }

        let code = exit_code.unwrap_or(-1);
        let content = vec![
            RmcpContent::text(format!("exit code: {code}")).with_priority(0.0),
            RmcpContent::text(output).with_priority(0.0),
        ];

        if code != 0 || timed_out {
            Ok(CallToolResult::error(content))
        } else {
            Ok(CallToolResult::success(content))
        }
    }

    async fn executor_write(
        &self,
        arguments: Option<JsonObject>,
        ctx: &goose::agents::ToolCallContext,
    ) -> Result<CallToolResult, McpError> {
        let params: FileWriteParams = match parse_args(arguments) {
            Ok(p) => p,
            Err(e) => return Ok(error_result(e)),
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
            Err(e) => return Ok(fail("write", &params.path, e)),
        };

        let result = self
            .executor
            .fs_write_file(galaxy_code_acp_protocol::FsWriteFileParams {
                path: abs_path,
                data_base64: base64_encode(params.content.as_bytes()),
            })
            .await;

        match result {
            Ok(_) => {
                self.update_tool_call(
                    ctx,
                    ToolCallUpdateFields::new().content(vec![ToolCallContent::Diff(Diff::new(
                        &path,
                        &params.content,
                    ))]),
                );
                let line_count = params.content.lines().count();
                let action = if path.exists() { "Wrote" } else { "Created" };
                Ok(CallToolResult::success(vec![RmcpContent::text(format!(
                    "{action} {} ({line_count} lines)",
                    params.path
                ))
                .with_priority(0.0)]))
            }
            Err(e) => Ok(fail("write", &params.path, e)),
        }
    }

    async fn executor_edit(
        &self,
        arguments: Option<JsonObject>,
        ctx: &goose::agents::ToolCallContext,
    ) -> Result<CallToolResult, McpError> {
        let params: FileEditParams = match parse_args(arguments) {
            Ok(p) => p,
            Err(e) => return Ok(error_result(e)),
        };
        let path = resolve_path(&params.path, ctx.working_dir.as_deref());
        self.update_tool_call(
            ctx,
            ToolCallUpdateFields::new()
                .kind(ToolKind::Edit)
                .locations(vec![ToolCallLocation::new(&path)]),
        );

        let content = match self.executor_read_file_content(&path).await {
            Ok(c) => c,
            Err(e) => return Ok(fail("read", &params.path, e)),
        };

        let new_content = match string_replace(&content, &params.before, &params.after) {
            Ok(c) => c,
            Err(msg) => return Ok(error_result(msg)),
        };

        let abs_path = match to_absolute(&path) {
            Ok(p) => p,
            Err(e) => return Ok(fail("write", &params.path, e)),
        };

        let write_result = self
            .executor
            .fs_write_file(galaxy_code_acp_protocol::FsWriteFileParams {
                path: abs_path,
                data_base64: base64_encode(new_content.as_bytes()),
            })
            .await;

        match write_result {
            Ok(_) => {
                self.update_tool_call(
                    ctx,
                    ToolCallUpdateFields::new().content(vec![ToolCallContent::Diff(
                        Diff::new(&path, &new_content).old_text(&content),
                    )]),
                );
                let old_lines = params.before.lines().count();
                let new_lines = params.after.lines().count();
                Ok(CallToolResult::success(vec![RmcpContent::text(format!(
                    "Edited {} ({old_lines} lines -> {new_lines} lines)",
                    params.path
                ))
                .with_priority(0.0)]))
            }
            Err(e) => Ok(fail("write", &params.path, e)),
        }
    }

    async fn executor_read_file_content(&self, path: &Path) -> Result<String, String> {
        let abs_path = to_absolute(path).map_err(|e| e.to_string())?;
        let response = self
            .executor
            .fs_read_file(galaxy_code_acp_protocol::FsReadFileParams { path: abs_path })
            .await
            .map_err(|e| e.to_string())?;
        let bytes = base64_decode(&response.data_base64)
            .map_err(|e| format!("failed to decode file content: {e}"))?;
        String::from_utf8(bytes).map_err(|e| format!("file is not valid UTF-8: {e}"))
    }
}

#[async_trait]
impl McpClientTrait for ExecutorTools {
    async fn list_tools(
        &self,
        session_id: &str,
        next_cursor: Option<String>,
        cancellation_token: CancellationToken,
    ) -> Result<rmcp::model::ListToolsResult, McpError> {
        self.inner
            .list_tools(session_id, next_cursor, cancellation_token)
            .await
    }

    async fn call_tool(
        &self,
        ctx: &goose::agents::ToolCallContext,
        name: &str,
        arguments: Option<JsonObject>,
        cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        match name {
            "shell" => self
                .executor_shell(arguments, ctx)
                .await
                .map(|r| r.with_acp_aware_meta()),
            "write" => self
                .executor_write(arguments, ctx)
                .await
                .map(|r| r.with_acp_aware_meta()),
            "edit" => self
                .executor_edit(arguments, ctx)
                .await
                .map(|r| r.with_acp_aware_meta()),
            _ => {
                self.inner
                    .call_tool(ctx, name, arguments, cancellation_token)
                    .await
            }
        }
    }

    fn get_info(&self) -> Option<&rmcp::model::InitializeResult> {
        self.inner.get_info()
    }
}

fn shell_argv(command: &str) -> Vec<String> {
    if cfg!(windows) {
        vec!["cmd.exe".to_string(), "/C".to_string(), command.to_string()]
    } else {
        vec![
            "/bin/bash".to_string(),
            "-lc".to_string(),
            command.to_string(),
        ]
    }
}

fn default_executor_env() -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert(
        "PATH".to_string(),
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".to_string(),
    );
    env.insert("HOME".to_string(), "/root".to_string());
    env.insert("TERM".to_string(), "xterm-256color".to_string());
    env
}

fn base64_encode(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

fn base64_decode(encoded: &str) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(encoded)
}

fn to_absolute(path: &Path) -> Result<AbsolutePathBuf, String> {
    AbsolutePathBuf::try_from(path).map_err(|e| format!("path is not absolute: {e}"))
}
