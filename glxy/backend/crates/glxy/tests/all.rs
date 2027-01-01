use glxy::agents::Agent;
use glxy::agents::AgentConfig;
use glxy::config::permission::PermissionManager;
use glxy::session::SessionManager;
use std::sync::Arc;
use tempfile::TempDir;

mod adversary_inspector_tests;
mod agent;
mod compaction;
mod repetition_inspector_tests;
mod session_id_propagation_test;
mod subprocess_cleanup;
mod thread_message_coalescing_test;
mod tool_inspection_manager_tests;

fn test_agent(dir: &TempDir) -> Agent {
    Agent::with_config(AgentConfig {
        session_manager: Arc::new(SessionManager::new(dir.path().to_owned())),
        permission_manager: Arc::new(PermissionManager::new(dir.path().to_owned())),
        disable_session_naming: true,
    })
}
