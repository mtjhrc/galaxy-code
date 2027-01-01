mod inspect;
use galaxy_code_acp_protocol::FsCopyParams;
use galaxy_code_acp_protocol::FsCopyResponse;
use galaxy_code_acp_protocol::FsCreateDirectoryParams;
use galaxy_code_acp_protocol::FsCreateDirectoryResponse;
use galaxy_code_acp_protocol::FsGetMetadataParams;
use galaxy_code_acp_protocol::FsGetMetadataResponse;
use galaxy_code_acp_protocol::FsReadDirectoryParams;
use galaxy_code_acp_protocol::FsReadDirectoryResponse;
use galaxy_code_acp_protocol::FsReadFileParams;
use galaxy_code_acp_protocol::FsReadFileResponse;
use galaxy_code_acp_protocol::FsRemoveParams;
use galaxy_code_acp_protocol::FsRemoveResponse;
use galaxy_code_acp_protocol::FsWriteFileParams;
use galaxy_code_acp_protocol::FsWriteFileResponse;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_executor_protocol::AnalyzeParams;
use galaxy_code_executor_protocol::AnalyzeResponse;
use galaxy_code_executor_protocol::ExecParams;
use galaxy_code_executor_protocol::ExecResponse;
use galaxy_code_executor_protocol::InitializeResponse;
use galaxy_code_executor_protocol::ListAgentsParams;
use galaxy_code_executor_protocol::ListAgentsResponse;
use galaxy_code_executor_protocol::ListSkillsParams;
use galaxy_code_executor_protocol::ListSkillsResponse;
use galaxy_code_executor_protocol::ReadParams;
use galaxy_code_executor_protocol::ReadProjectHintsParams;
use galaxy_code_executor_protocol::ReadProjectHintsResponse;
use galaxy_code_executor_protocol::ReadResponse;
use galaxy_code_executor_protocol::TerminateParams;
use galaxy_code_executor_protocol::TerminateResponse;
use galaxy_code_executor_protocol::WriteParams;
use galaxy_code_executor_protocol::WriteResponse;

use crate::rpc::RpcNotificationSender;
use crate::server::file_system_handler::FileSystemHandler;
use crate::server::process_handler::ProcessHandler;
use crate::server::tools_handler::ToolsHandler;

#[derive(Clone)]
pub(crate) struct ExecServerHandler {
    relays: std::sync::Arc<tokio::sync::Mutex<super::relay::Relays>>,
    process: ProcessHandler,
    file_system: FileSystemHandler,
    tools: ToolsHandler,
}

impl ExecServerHandler {
    pub(crate) fn new(notifications: RpcNotificationSender) -> Self {
        Self {
            relays: Default::default(),
            process: ProcessHandler::new(notifications),
            file_system: FileSystemHandler::default(),
            tools: ToolsHandler,
        }
    }

    pub(super) async fn relay(
        &self,
        op: galaxy_code_executor_protocol::relay::Relay,
    ) -> Result<galaxy_code_executor_protocol::relay::Reply, JSONRPCErrorError> {
        self.process.require_initialized_for("relay")?;
        super::relay::Relays::request(&self.relays, op).await
    }

    pub(crate) async fn shutdown(&self) {
        self.process.shutdown().await;
    }

    pub(crate) fn initialize(&self) -> Result<InitializeResponse, JSONRPCErrorError> {
        self.process.initialize()
    }

    pub(crate) fn initialized(&self) -> Result<(), String> {
        self.process.initialized()
    }

    pub(crate) async fn exec(&self, params: ExecParams) -> Result<ExecResponse, JSONRPCErrorError> {
        self.process.exec(params).await
    }

    pub(crate) async fn editor(
        &self,
        params: galaxy_code_executor_protocol::editor::EditorRequest,
    ) -> Result<galaxy_code_executor_protocol::editor::Reply, JSONRPCErrorError> {
        self.process.editor(params).await
    }

    pub(crate) async fn exec_read(
        &self,
        params: ReadParams,
    ) -> Result<ReadResponse, JSONRPCErrorError> {
        self.process.exec_read(params).await
    }

    pub(crate) async fn exec_write(
        &self,
        params: WriteParams,
    ) -> Result<WriteResponse, JSONRPCErrorError> {
        self.process.exec_write(params).await
    }

    pub(crate) async fn terminate(
        &self,
        params: TerminateParams,
    ) -> Result<TerminateResponse, JSONRPCErrorError> {
        self.process.terminate(params).await
    }

    pub(crate) async fn fs_read_file(
        &self,
        params: FsReadFileParams,
    ) -> Result<FsReadFileResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.read_file(params).await
    }

    pub(crate) async fn fs_write_file(
        &self,
        params: FsWriteFileParams,
    ) -> Result<FsWriteFileResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.write_file(params).await
    }

    pub(crate) async fn fs_create_directory(
        &self,
        params: FsCreateDirectoryParams,
    ) -> Result<FsCreateDirectoryResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.create_directory(params).await
    }

    pub(crate) async fn fs_get_metadata(
        &self,
        params: FsGetMetadataParams,
    ) -> Result<FsGetMetadataResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.get_metadata(params).await
    }

    pub(crate) async fn fs_read_directory(
        &self,
        params: FsReadDirectoryParams,
    ) -> Result<FsReadDirectoryResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.read_directory(params).await
    }

    pub(crate) async fn fs_remove(
        &self,
        params: FsRemoveParams,
    ) -> Result<FsRemoveResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.remove(params).await
    }

    pub(crate) async fn fs_copy(
        &self,
        params: FsCopyParams,
    ) -> Result<FsCopyResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.copy(params).await
    }

    pub(crate) async fn fs_read_project_hints(
        &self,
        params: ReadProjectHintsParams,
    ) -> Result<ReadProjectHintsResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("filesystem")?;
        self.file_system.read_project_hints(params).await
    }

    pub(crate) async fn tools_analyze(
        &self,
        params: AnalyzeParams,
    ) -> Result<AnalyzeResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("tools")?;
        self.tools.analyze(params).await
    }

    pub(crate) async fn tools_list_skills(
        &self,
        params: ListSkillsParams,
    ) -> Result<ListSkillsResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("tools")?;
        self.tools.list_skills(params).await
    }

    pub(crate) async fn tools_list_agents(
        &self,
        params: ListAgentsParams,
    ) -> Result<ListAgentsResponse, JSONRPCErrorError> {
        self.process.require_initialized_for("tools")?;
        self.tools.list_agents(params).await
    }
}

#[cfg(test)]
mod tests;
