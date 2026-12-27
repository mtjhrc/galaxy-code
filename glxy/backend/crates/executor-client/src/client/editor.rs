use galaxy_code_executor_protocol::ProcessId;
use galaxy_code_executor_protocol::editor::Draft;
use galaxy_code_executor_protocol::editor::EditorAction;
use galaxy_code_executor_protocol::editor::EditorRequest;
use galaxy_code_executor_protocol::editor::METHOD;
use galaxy_code_executor_protocol::editor::Operation;
use galaxy_code_executor_protocol::editor::Reply;

use super::ExecServerClient;
use super::ExecServerError;

impl ExecServerClient {
    async fn editor(
        &self,
        process_id: &ProcessId,
        path: &str,
        operation: Operation,
    ) -> Result<Reply, ExecServerError> {
        Ok(self
            .inner
            .client
            .call(
                METHOD,
                &EditorRequest {
                    process_id: process_id.clone(),
                    path: path.to_owned(),
                    operation,
                },
            )
            .await?)
    }

    pub async fn editor_read(
        &self,
        process_id: &ProcessId,
        path: &str,
    ) -> Result<Draft, ExecServerError> {
        match self.editor(process_id, path, Operation::Read).await? {
            Reply::Draft(draft) => Ok(draft),
            Reply::Done => Err(ExecServerError::Protocol("missing editor draft".into())),
        }
    }

    pub async fn editor_write(
        &self,
        process_id: &ProcessId,
        path: &str,
        revision: u64,
        content: String,
    ) -> Result<(), ExecServerError> {
        let operation = Operation::Write(Draft { revision, content });
        match self.editor(process_id, path, operation).await? {
            Reply::Done => Ok(()),
            Reply::Draft(_) => Err(ExecServerError::Protocol("unexpected editor draft".into())),
        }
    }

    pub async fn editor_close(
        &self,
        process_id: &ProcessId,
        path: &str,
        action: EditorAction,
    ) -> Result<(), ExecServerError> {
        match self
            .editor(process_id, path, Operation::Close { action })
            .await?
        {
            Reply::Done => Ok(()),
            Reply::Draft(_) => Err(ExecServerError::Protocol("unexpected editor draft".into())),
        }
    }
}
