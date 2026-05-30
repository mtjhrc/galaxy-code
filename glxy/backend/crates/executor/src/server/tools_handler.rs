use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_executor_protocol::AnalyzeParams;
use galaxy_code_executor_protocol::AnalyzeResponse;
use galaxy_code_executor_protocol::ListAgentsParams;
use galaxy_code_executor_protocol::ListAgentsResponse;
use galaxy_code_executor_protocol::ListSkillsParams;
use galaxy_code_executor_protocol::ListSkillsResponse;

use crate::tools::agents::run_list_agents;
use crate::tools::analyze::run_analyze;
use crate::tools::skills::run_list_skills;

use super::jsonrpc::internal_error;

/// Handles high-level analysis and discovery tool calls dispatched by the session server.
///
/// All methods in this handler run synchronously on a blocking thread pool to avoid
/// blocking the async executor with CPU-intensive work (tree-sitter parsing, filesystem walks).
#[derive(Clone, Default)]
pub(crate) struct ToolsHandler;

impl ToolsHandler {
    pub(crate) async fn analyze(
        &self,
        params: AnalyzeParams,
    ) -> Result<AnalyzeResponse, JSONRPCErrorError> {
        tokio::task::spawn_blocking(move || run_analyze(params))
            .await
            .map_err(|e| internal_error(format!("analyze task panicked: {e}")))
    }

    pub(crate) async fn list_skills(
        &self,
        params: ListSkillsParams,
    ) -> Result<ListSkillsResponse, JSONRPCErrorError> {
        tokio::task::spawn_blocking(move || run_list_skills(params))
            .await
            .map_err(|e| internal_error(format!("list_skills task panicked: {e}")))
    }

    pub(crate) async fn list_agents(
        &self,
        params: ListAgentsParams,
    ) -> Result<ListAgentsResponse, JSONRPCErrorError> {
        tokio::task::spawn_blocking(move || run_list_agents(params))
            .await
            .map_err(|e| internal_error(format!("list_agents task panicked: {e}")))
    }
}
