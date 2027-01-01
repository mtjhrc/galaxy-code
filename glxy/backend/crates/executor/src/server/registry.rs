use std::sync::Arc;

use galaxy_code_acp_protocol::FsCopyParams;
use galaxy_code_acp_protocol::FsCreateDirectoryParams;
use galaxy_code_acp_protocol::FsGetMetadataParams;
use galaxy_code_acp_protocol::FsReadDirectoryParams;
use galaxy_code_acp_protocol::FsReadFileParams;
use galaxy_code_acp_protocol::FsRemoveParams;
use galaxy_code_acp_protocol::FsWriteFileParams;
use galaxy_code_executor_protocol::ANALYZE_METHOD;
use galaxy_code_executor_protocol::AnalyzeParams;
use galaxy_code_executor_protocol::EXEC_METHOD;
use galaxy_code_executor_protocol::EXEC_READ_METHOD;
use galaxy_code_executor_protocol::EXEC_TERMINATE_METHOD;
use galaxy_code_executor_protocol::EXEC_WRITE_METHOD;
use galaxy_code_executor_protocol::ExecParams;
use galaxy_code_executor_protocol::FS_COPY_METHOD;
use galaxy_code_executor_protocol::FS_CREATE_DIRECTORY_METHOD;
use galaxy_code_executor_protocol::FS_GET_METADATA_METHOD;
use galaxy_code_executor_protocol::FS_READ_DIRECTORY_METHOD;
use galaxy_code_executor_protocol::FS_READ_FILE_METHOD;
use galaxy_code_executor_protocol::FS_READ_PROJECT_HINTS_METHOD;
use galaxy_code_executor_protocol::FS_REMOVE_METHOD;
use galaxy_code_executor_protocol::FS_WRITE_FILE_METHOD;
use galaxy_code_executor_protocol::INITIALIZE_METHOD;
use galaxy_code_executor_protocol::INITIALIZED_METHOD;
use galaxy_code_executor_protocol::InitializeParams;
use galaxy_code_executor_protocol::LIST_AGENTS_METHOD;
use galaxy_code_executor_protocol::LIST_SKILLS_METHOD;
use galaxy_code_executor_protocol::ListAgentsParams;
use galaxy_code_executor_protocol::ListSkillsParams;
use galaxy_code_executor_protocol::ReadParams;
use galaxy_code_executor_protocol::ReadProjectHintsParams;
use galaxy_code_executor_protocol::TerminateParams;
use galaxy_code_executor_protocol::WriteParams;

use crate::rpc::RpcRouter;
use crate::server::ExecServerHandler;

pub(crate) fn build_router() -> RpcRouter<ExecServerHandler> {
    let mut router = RpcRouter::new();
    router.request(
        galaxy_code_executor_protocol::editor::METHOD,
        |handler: Arc<ExecServerHandler>, params| async move { handler.editor(params).await },
    );
    router.request(
        galaxy_code_executor_protocol::inspect::METHOD,
        |handler: Arc<ExecServerHandler>, params| async move { handler.inspect(params).await },
    );
    router.request(
        INITIALIZE_METHOD,
        |handler: Arc<ExecServerHandler>, _params: InitializeParams| async move {
            handler.initialize()
        },
    );
    router.notification(
        INITIALIZED_METHOD,
        |handler: Arc<ExecServerHandler>, _params: serde_json::Value| async move {
            handler.initialized()
        },
    );
    router.request(
        galaxy_code_executor_protocol::relay::METHOD,
        |handler: Arc<ExecServerHandler>, params| async move { handler.relay(params).await },
    );
    router.request(
        EXEC_METHOD,
        |handler: Arc<ExecServerHandler>, params: ExecParams| async move { handler.exec(params).await },
    );
    router.request(
        EXEC_READ_METHOD,
        |handler: Arc<ExecServerHandler>, params: ReadParams| async move {
            handler.exec_read(params).await
        },
    );
    router.request(
        EXEC_WRITE_METHOD,
        |handler: Arc<ExecServerHandler>, params: WriteParams| async move {
            handler.exec_write(params).await
        },
    );
    router.request(
        EXEC_TERMINATE_METHOD,
        |handler: Arc<ExecServerHandler>, params: TerminateParams| async move {
            handler.terminate(params).await
        },
    );
    router.request(
        FS_READ_FILE_METHOD,
        |handler: Arc<ExecServerHandler>, params: FsReadFileParams| async move {
            handler.fs_read_file(params).await
        },
    );
    router.request(
        FS_WRITE_FILE_METHOD,
        |handler: Arc<ExecServerHandler>, params: FsWriteFileParams| async move {
            handler.fs_write_file(params).await
        },
    );
    router.request(
        FS_CREATE_DIRECTORY_METHOD,
        |handler: Arc<ExecServerHandler>, params: FsCreateDirectoryParams| async move {
            handler.fs_create_directory(params).await
        },
    );
    router.request(
        FS_GET_METADATA_METHOD,
        |handler: Arc<ExecServerHandler>, params: FsGetMetadataParams| async move {
            handler.fs_get_metadata(params).await
        },
    );
    router.request(
        FS_READ_DIRECTORY_METHOD,
        |handler: Arc<ExecServerHandler>, params: FsReadDirectoryParams| async move {
            handler.fs_read_directory(params).await
        },
    );
    router.request(
        FS_REMOVE_METHOD,
        |handler: Arc<ExecServerHandler>, params: FsRemoveParams| async move {
            handler.fs_remove(params).await
        },
    );
    router.request(
        FS_COPY_METHOD,
        |handler: Arc<ExecServerHandler>, params: FsCopyParams| async move {
            handler.fs_copy(params).await
        },
    );
    router.request(
        FS_READ_PROJECT_HINTS_METHOD,
        |handler: Arc<ExecServerHandler>, params: ReadProjectHintsParams| async move {
            handler.fs_read_project_hints(params).await
        },
    );
    router.request(
        ANALYZE_METHOD,
        |handler: Arc<ExecServerHandler>, params: AnalyzeParams| async move {
            handler.tools_analyze(params).await
        },
    );
    router.request(
        LIST_SKILLS_METHOD,
        |handler: Arc<ExecServerHandler>, params: ListSkillsParams| async move {
            handler.tools_list_skills(params).await
        },
    );
    router.request(
        LIST_AGENTS_METHOD,
        |handler: Arc<ExecServerHandler>, params: ListAgentsParams| async move {
            handler.tools_list_agents(params).await
        },
    );
    router
}
