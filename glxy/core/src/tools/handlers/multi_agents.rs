//! Implements the collaboration tool surface for spawning and managing sub-agents.
//!
//! This handler translates model tool calls into `AgentControl` operations and keeps spawned
//! agents aligned with the live turn that created them. Sub-agents start from the turn's effective
//! config, inherit runtime-only state such as provider, approval policy, sandbox, and cwd, and
//! then optionally layer role-specific config on top.

use crate::agent::AgentStatus;
use crate::agent::exceeds_thread_spawn_depth_limit;
use crate::function_tool::FunctionCallError;
use crate::galaxy_code::Session;
use crate::galaxy_code::TurnContext;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;
pub(crate) use crate::tools::handlers::multi_agents_common::*;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::ToolHandler;
use crate::tools::registry::ToolKind;
use galaxy_code_protocol::ThreadId;
use galaxy_code_protocol::models::ResponseInputItem;
use galaxy_code_protocol::openai_models::ReasoningEffort;
use galaxy_code_protocol::protocol::CollabAgentInteractionBeginEvent;
use galaxy_code_protocol::protocol::CollabAgentInteractionEndEvent;
use galaxy_code_protocol::protocol::CollabAgentRef;
use galaxy_code_protocol::protocol::CollabAgentSpawnBeginEvent;
use galaxy_code_protocol::protocol::CollabAgentSpawnEndEvent;
use galaxy_code_protocol::protocol::CollabCloseBeginEvent;
use galaxy_code_protocol::protocol::CollabCloseEndEvent;
use galaxy_code_protocol::protocol::CollabResumeBeginEvent;
use galaxy_code_protocol::protocol::CollabResumeEndEvent;
use galaxy_code_protocol::protocol::CollabWaitingBeginEvent;
use galaxy_code_protocol::protocol::CollabWaitingEndEvent;
use galaxy_code_protocol::user_input::UserInput;
use serde::Deserialize;
use serde::Serialize;

pub(crate) fn parse_agent_id_target(target: &str) -> Result<ThreadId, FunctionCallError> {
    ThreadId::from_string(target).map_err(|err| {
        FunctionCallError::RespondToModel(format!("invalid agent id {target}: {err:?}"))
    })
}

pub(crate) fn parse_agent_id_targets(
    targets: Vec<String>,
) -> Result<Vec<ThreadId>, FunctionCallError> {
    if targets.is_empty() {
        return Err(FunctionCallError::RespondToModel(
            "agent ids must be non-empty".to_string(),
        ));
    }

    targets
        .into_iter()
        .map(|target| parse_agent_id_target(&target))
        .collect()
}

pub(crate) use close_agent::Handler as CloseAgentHandler;
pub(crate) use resume_agent::Handler as ResumeAgentHandler;
pub(crate) use send_input::Handler as SendInputHandler;
pub(crate) use spawn::Handler as SpawnAgentHandler;
pub(crate) use wait::Handler as WaitAgentHandler;

pub mod close_agent;
mod resume_agent;
mod send_input;
mod spawn;
pub(crate) mod wait;

#[cfg(test)]
#[path = "multi_agents_tests.rs"]
mod tests;
