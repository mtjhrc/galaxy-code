use agent_client_protocol::v1::schema::ReadTextFileRequest;
use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::v1::schema::WriteTextFileRequest;
use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use galaxy_code_acp_protocol::FsReadFileParams;
use galaxy_code_acp_protocol::FsWriteFileParams;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::ExecServerError;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ToolBackendError {
    #[error("executor error: {0}")]
    Executor(#[from] ExecServerError),
    #[error("ACP frontend error: {0}")]
    Acp(String),
    #[error("base64 decode error: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("file is not valid UTF-8: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
}

/// Filesystem operations for the `ToolRouter`, served either by an
/// executor or by the ACP client. The `FsRouter` picks one per path.
#[async_trait]
pub(crate) trait ToolBackend: Send + Sync {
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
}

// ---------------------------------------------------------------------------
// RpcToolBackend — routes to an Executor over JSON-RPC
// ---------------------------------------------------------------------------

pub(crate) struct RpcToolBackend {
    pub(crate) client: ExecServerClient,
}

#[async_trait]
impl ToolBackend for RpcToolBackend {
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
}

// ---------------------------------------------------------------------------
// AcpFsBackend — routes filesystem operations to the ACP frontend (TUI)
// ---------------------------------------------------------------------------

pub(crate) struct AcpFsBackend {
    pub(crate) cx: crate::server::Endpoint,
    pub(crate) session_id: SessionId,
}

#[async_trait]
impl ToolBackend for AcpFsBackend {
    async fn fs_read(
        &self,
        path: &AbsolutePathBuf,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<String, ToolBackendError> {
        let req = ReadTextFileRequest::new(self.session_id.clone(), path.as_path().to_path_buf());
        let response = self
            .cx
            .connection()
            .map_err(|e| ToolBackendError::Acp(e.to_string()))?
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
            .connection()
            .map_err(|e| ToolBackendError::Acp(e.to_string()))?
            .send_request(req)
            .block_task()
            .await
            .map_err(|e| ToolBackendError::Acp(e.to_string()))?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub(crate) fn apply_line_limit(content: &str, line: Option<u32>, limit: Option<u32>) -> String {
    if line.is_none() && limit.is_none() {
        return content.to_owned();
    }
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

#[cfg(test)]
mod tests {
    use super::apply_line_limit;
    use pretty_assertions::assert_eq;

    #[test]
    fn unrestricted_reads_preserve_line_endings() {
        let text = "one\r\ntwo\n\n";
        assert_eq!(apply_line_limit(text, None, None), text);
        assert_eq!(apply_line_limit(text, Some(2), Some(1)), "two");
    }
}
