use crate::agents::ExtensionManager;
use crate::config::permission::PermissionLevel;
use crate::config::PermissionManager;
use crate::conversation::message::Message;
use crate::conversation::message::ToolRequest;
use crate::permission::PermissionCheckResult;
use crate::tool_inspection::InspectionAction;
use crate::tool_inspection::InspectionResult;
use crate::tool_inspection::ToolInspector;
use anyhow::Result;
use async_trait::async_trait;
use std::sync::Arc;
use std::sync::Weak;

/// Permission Inspector that handles tool permission checking
pub struct PermissionInspector {
    pub permission_manager: Arc<PermissionManager>,
    extension_manager: Weak<ExtensionManager>,
}

impl PermissionInspector {
    pub fn new(
        permission_manager: Arc<PermissionManager>,
        extension_manager: Weak<ExtensionManager>,
    ) -> Self {
        Self {
            permission_manager,
            extension_manager,
        }
    }

    /// Process inspection results into permission decisions
    /// This method takes all inspection results and converts them into a PermissionCheckResult
    /// that can be used by the agent to determine which tools to approve, deny, or ask for approval
    pub fn process_inspection_results(
        &self,
        remaining_requests: &[ToolRequest],
        inspection_results: &[InspectionResult],
    ) -> PermissionCheckResult {
        use crate::tool_inspection::apply_inspection_results_to_permissions;

        // Start with permission inspector's decisions as the baseline
        let mut permission_check_result = PermissionCheckResult {
            approved: vec![],
            needs_approval: vec![],
            denied: vec![],
        };

        // Apply permission inspector results first (baseline behavior)
        let permission_results: Vec<_> = inspection_results
            .iter()
            .filter(|result| result.inspector_name == "permission")
            .collect();

        for request in remaining_requests {
            // Find the permission decision for this request
            if let Some(permission_result) = permission_results
                .iter()
                .find(|result| result.tool_request_id == request.id)
            {
                match permission_result.action {
                    InspectionAction::Allow => {
                        permission_check_result.approved.push(request.clone());
                    }
                    InspectionAction::Deny => {
                        permission_check_result.denied.push(request.clone());
                    }
                    InspectionAction::RequireApproval(_) => {
                        permission_check_result.needs_approval.push(request.clone());
                    }
                }
            } else {
                // If no permission result found, default to needs approval for safety
                permission_check_result.needs_approval.push(request.clone());
            }
        }

        // Apply security and other inspector results as overrides
        let non_permission_results: Vec<_> = inspection_results
            .iter()
            .filter(|result| result.inspector_name != "permission")
            .cloned()
            .collect();

        if !non_permission_results.is_empty() {
            permission_check_result = apply_inspection_results_to_permissions(
                permission_check_result,
                &non_permission_results,
            );
        }

        permission_check_result
    }
}

#[async_trait]
impl ToolInspector for PermissionInspector {
    fn name(&self) -> &'static str {
        "permission"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    async fn inspect(
        &self,
        _session_id: &str,
        tool_requests: &[ToolRequest],
        _messages: &[Message],
    ) -> Result<Vec<InspectionResult>> {
        let mut results = Vec::new();
        let permission_manager = &self.permission_manager;

        for request in tool_requests {
            if let Ok(tool_call) = &request.tool_call {
                let tool_name = &tool_call.name;

                // Ask the trusted client, never the model or tool annotations,
                // whether approval is bound to an individual execution target.
                let routed = match (tool_name.split_once("__"), self.extension_manager.upgrade()) {
                    (Some((owner, _)), Some(manager)) => manager
                        .get_server_client(owner)
                        .await
                        .is_some_and(|client| client.handles_tool_approval()),
                    _ => false,
                };

                let (action, reason) = match permission_manager.get_user_permission(tool_name) {
                    Some(PermissionLevel::NeverAllow) => {
                        (InspectionAction::Deny, "User denied this tool")
                    }
                    _ if routed => (
                        InspectionAction::Allow,
                        "Router checks the live executor at dispatch",
                    ),
                    Some(PermissionLevel::AlwaysAllow) => {
                        (InspectionAction::Allow, "User allowed this tool")
                    }
                    Some(PermissionLevel::AskBefore) | None => (
                        InspectionAction::RequireApproval(None),
                        "User confirmation required",
                    ),
                };
                results.push(InspectionResult {
                    tool_request_id: request.id.clone(),
                    action,
                    reason: reason.into(),
                    confidence: 1.0,
                    inspector_name: self.name().into(),
                    finding_id: None,
                });
            }
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rmcp::model::CallToolRequestParams;
    use rmcp::object;
    use test_case::test_case;

    #[test_case(None, InspectionAction::RequireApproval(None); "unconfigured")]
    #[test_case(Some(PermissionLevel::AlwaysAllow), InspectionAction::Allow; "allowed")]
    #[test_case(Some(PermissionLevel::NeverAllow), InspectionAction::Deny; "denied")]
    #[test_case(Some(PermissionLevel::AskBefore), InspectionAction::RequireApproval(None); "ask")]
    #[tokio::test]
    async fn test_inspect_action(rule: Option<PermissionLevel>, expected: InspectionAction) {
        let dir = tempfile::tempdir().unwrap();
        let pm = Arc::new(PermissionManager::new(dir.path().to_path_buf()));
        if let Some(level) = rule {
            pm.update_user_permission("search__query", level);
        }
        let inspector = PermissionInspector::new(pm, Weak::new());
        let req = ToolRequest {
            id: "req".into(),
            tool_call: Ok(CallToolRequestParams::new("search__query").with_arguments(object!({}))),
            metadata: None,
            tool_meta: None,
        };
        let results = inspector
            .inspect(glxy_test_support::TEST_SESSION_ID, &[req], &[])
            .await
            .unwrap();
        assert_eq!(results[0].action, expected);
    }
}
