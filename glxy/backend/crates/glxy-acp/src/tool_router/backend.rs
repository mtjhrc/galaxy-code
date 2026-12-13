use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use super::params::ShellParams;
use agent_client_protocol::v1::schema::ReadTextFileRequest;
use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::v1::schema::WriteTextFileRequest;
use agent_client_protocol::Client;
use agent_client_protocol::ConnectionTo;
use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use galaxy_code_acp_protocol::FsReadFileParams;
use galaxy_code_acp_protocol::FsWriteFileParams;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::ExecServerError;
use galaxy_code_executor_protocol::ExecParams;
use galaxy_code_executor_protocol::ProcessId;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use glxy::agents::ToolCallContext;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use tracing::error;

use crate::tools::AcpAwareToolMeta;

const READ_POLL_WAIT_MS: u64 = 200;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ToolBackendError {
    #[error("executor error: {0}")]
    Executor(#[from] ExecServerError),
    #[error("ACP frontend error: {0}")]
    Acp(String),
    #[error("operation not supported by this backend")]
    NotSupported,
    #[error("base64 decode error: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("file is not valid UTF-8: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
    #[error("path is not absolute: {0}")]
    NotAbsolute(String),
}

/// A backend that can execute shell commands and/or filesystem operations
/// on behalf of the ToolRouter.
///
/// Implementations must be Send + Sync. Not all backends support all
/// operations — callers must check `supports_shell()` before calling
/// `exec_shell()`.
#[async_trait]
pub(crate) trait ToolBackend: Send + Sync {
    /// Runs `params.command` in `cwd`, a path in the executor's namespace.
    async fn exec_shell(
        &self,
        params: ShellParams,
        cwd: PathBuf,
        ctx: &ToolCallContext,
    ) -> Result<CallToolResult, ToolBackendError>;

    async fn fs_read(
        &self,
        path: &AbsolutePathBuf,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<String, ToolBackendError>;

    async fn fs_write(
        &self,
        path: &AbsolutePathBuf,
        content: String,
    ) -> Result<(), ToolBackendError>;

    /// Returns true only for `RpcToolBackend`.
    /// `AcpFsBackend` returns false — shell must never route to ACP.
    fn supports_shell(&self) -> bool;
}

// ---------------------------------------------------------------------------
// RpcToolBackend — routes to an Executor over JSON-RPC
// ---------------------------------------------------------------------------

pub(crate) struct RpcToolBackend {
    pub(crate) client: ExecServerClient,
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

/// Variables set on top of the executor's environment so that commands
/// never wait for a pager.
fn non_interactive_env() -> HashMap<String, String> {
    HashMap::from([
        ("PAGER".to_string(), "cat".to_string()),
        ("GIT_PAGER".to_string(), "cat".to_string()),
    ])
}

fn error_result(msg: impl std::fmt::Display) -> CallToolResult {
    CallToolResult::error(vec![Content::text(msg.to_string()).with_priority(0.0)])
}

#[async_trait]
impl ToolBackend for RpcToolBackend {
    async fn exec_shell(
        &self,
        params: ShellParams,
        cwd: PathBuf,
        ctx: &ToolCallContext,
    ) -> Result<CallToolResult, ToolBackendError> {
        let process_id = ProcessId::new(format!("shell-{}", uuid::Uuid::now_v7()));

        let exec_result = self
            .client
            .exec(ExecParams {
                process_id: process_id.clone(),
                argv: shell_argv(&params.command),
                cwd,
                env: non_interactive_env(),
                tty: false,
                arg0: None,
            })
            .await;

        if let Err(err) = exec_result {
            return Ok(error_result(format!("Failed to start command: {err}")));
        }

        let session = match self.client.register_session(&process_id).await {
            Ok(s) => s,
            Err(err) => {
                return Ok(error_result(format!("Failed to register session: {err}")));
            }
        };

        let result = poll_process_output(&session, ctx, params.timeout_secs).await;
        session.unregister().await;
        Ok(result.with_acp_aware_meta())
    }

    async fn fs_read(
        &self,
        path: &AbsolutePathBuf,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<String, ToolBackendError> {
        let response = self
            .client
            .fs_read_file(FsReadFileParams { path: path.clone() })
            .await?;
        let bytes = BASE64.decode(&response.data_base64)?;
        let content = String::from_utf8(bytes)?;
        Ok(apply_line_limit(&content, line, limit))
    }

    async fn fs_write(
        &self,
        path: &AbsolutePathBuf,
        content: String,
    ) -> Result<(), ToolBackendError> {
        self.client
            .fs_write_file(FsWriteFileParams {
                path: path.clone(),
                data_base64: BASE64.encode(content.as_bytes()),
            })
            .await?;
        Ok(())
    }

    fn supports_shell(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// AcpFsBackend — routes filesystem operations to the ACP frontend (TUI)
// ---------------------------------------------------------------------------

pub(crate) struct AcpFsBackend {
    pub(crate) capabilities: agent_client_protocol::v1::schema::FileSystemCapabilities,
    pub(crate) cx: ConnectionTo<Client>,
    pub(crate) session_id: SessionId,
}

#[async_trait]
impl ToolBackend for AcpFsBackend {
    async fn exec_shell(
        &self,
        _params: ShellParams,
        _cwd: PathBuf,
        _ctx: &ToolCallContext,
    ) -> Result<CallToolResult, ToolBackendError> {
        // Shell must never route to ACP — callers must check supports_shell() first.
        panic!("AcpFsBackend::exec_shell called — this is a bug; check supports_shell() before calling exec_shell()");
    }

    async fn fs_read(
        &self,
        path: &AbsolutePathBuf,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<String, ToolBackendError> {
        let req = ReadTextFileRequest::new(self.session_id.clone(), path.as_path().to_path_buf());
        let response = self
            .cx
            .send_request(req)
            .block_task()
            .await
            .map_err(|e| ToolBackendError::Acp(e.to_string()))?;
        Ok(apply_line_limit(&response.content, line, limit))
    }

    async fn fs_write(
        &self,
        path: &AbsolutePathBuf,
        content: String,
    ) -> Result<(), ToolBackendError> {
        let req = WriteTextFileRequest::new(
            self.session_id.clone(),
            path.as_path().to_path_buf(),
            content,
        );
        self.cx
            .send_request(req)
            .block_task()
            .await
            .map_err(|e| ToolBackendError::Acp(e.to_string()))?;
        Ok(())
    }

    fn supports_shell(&self) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

async fn poll_process_output(
    session: &galaxy_code_executor_client::Session,
    ctx: &ToolCallContext,
    timeout_secs: Option<u64>,
) -> CallToolResult {
    let mut output = String::new();
    let mut exit_code: Option<i32> = None;
    let mut after_seq: Option<u64> = None;
    let mut timed_out = false;

    let deadline = timeout_secs.map(|secs| tokio::time::Instant::now() + Duration::from_secs(secs));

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
            Err(err) => return error_result(format!("Executor read error: {err}")),
        };

        for chunk in &response.chunks {
            let text = String::from_utf8_lossy(&chunk.chunk.0);
            output.push_str(&text);
            if let Some(ref stream) = ctx.output_stream {
                if let Err(e) = stream.send(text.into_owned()) {
                    error!("output stream send error: {e}");
                }
            }
        }

        // The executor returns chunks after `after_seq`, exclusive.
        if let Some(last) = response.chunks.last() {
            after_seq = Some(last.seq);
        }

        if let Some(code) = response.exit_code {
            exit_code = Some(code);
        }

        if response.closed {
            break;
        }
    }

    if timed_out {
        output.push_str("\n[command timed out]");
    }

    let exit_str = match exit_code {
        Some(0) => String::new(),
        Some(code) => format!("\n[exit code: {code}]"),
        None if timed_out => String::new(),
        None => "\n[process closed without exit code]".to_string(),
    };

    let full_output = format!("{output}{exit_str}");
    let success = exit_code == Some(0) || (exit_code.is_none() && !timed_out);

    if success {
        CallToolResult::success(vec![Content::text(full_output).with_priority(0.0)])
    } else {
        CallToolResult::error(vec![Content::text(full_output).with_priority(0.0)])
    }
}

pub(crate) fn apply_line_limit(content: &str, line: Option<u32>, limit: Option<u32>) -> String {
    let start = line.unwrap_or(1).saturating_sub(1) as usize;
    let lines: Vec<&str> = content.lines().collect();
    let slice = &lines[start.min(lines.len())..];
    let slice = if let Some(l) = limit {
        &slice[..slice.len().min(l as usize)]
    } else {
        slice
    };
    slice.join("\n")
}
