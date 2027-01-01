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
        session_id: &str,
        tool_requests: &[ToolRequest],
        _messages: &[Message],
    ) -> Result<Vec<InspectionResult>> {
        let mut results = Vec::new();
        let permission_manager = &self.permission_manager;

        for request in tool_requests {
            if let Ok(tool_call) = &request.tool_call {
                let tool_name = &tool_call.name;

                // Resolve unprefixed platform tools exactly as dispatch does. Never
                // trust names or MCP annotations to grant permission.
                let tool = match self.extension_manager.upgrade() {
                    Some(manager) => manager.resolve_tool(session_id, tool_name).await.ok(),
                    None => None,
                };

                let (action, reason) = match permission_manager.get_user_permission(tool_name) {
                    Some(PermissionLevel::NeverAllow) => {
                        (InspectionAction::Deny, "User denied this tool")
                    }
                    _ if tool
                        .as_ref()
                        .is_some_and(|t| t.client.handles_tool_approval()) =>
                    {
                        (
                            InspectionAction::Allow,
                            "Router checks the live executor at dispatch",
                        )
                    }
                    Some(PermissionLevel::AlwaysAllow) => {
                        (InspectionAction::Allow, "User allowed this tool")
                    }
                    None if tool.is_some_and(|t| {
                        t.actual_tool_name == tool_name.as_ref()
                            && t.client.allows_by_default(
                                &t.actual_tool_name,
                                tool_call.arguments.as_ref(),
                            )
                    }) =>
                    {
                        (InspectionAction::Allow, "Built-in tool allowed by default")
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

    #[tokio::test]
    async fn summon_defaults_apply_only_to_the_builtin_client_and_respect_rules() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manager = Arc::new(ExtensionManager::new_without_provider(dir.path().into()));
        let permissions = Arc::new(PermissionManager::new(dir.path().into()));
        let inspector = PermissionInspector::new(permissions.clone(), Arc::downgrade(&manager));
        let check = async |name: &'static str, args| {
            let req = ToolRequest {
                id: "req".into(),
                tool_call: Ok(CallToolRequestParams::new(name).with_arguments(args)),
                metadata: None,
                tool_meta: None,
            };
            inspector
                .inspect(glxy_test_support::TEST_SESSION_ID, &[req], &[])
                .await
                .unwrap()
                .remove(0)
                .action
        };
        let ask = InspectionAction::RequireApproval(None);
        assert_eq!(check("load", object!({})).await, ask);
        manager
            .add_extension(
                crate::agents::extension::ExtensionConfig::Platform {
                    name: "summon".into(),
                    display_name: None,
                    description: "Summon".into(),
                    bundled: None,
                    available_tools: vec![],
                },
                None,
                None,
            )
            .await?;
        assert_eq!(
            check("delegate", object!({"instructions":"write", "async":true})).await,
            InspectionAction::Allow
        );
        assert_eq!(
            check("load", object!({"source":"20261231_10"})).await,
            InspectionAction::Allow
        );
        assert_eq!(check("external__load", object!({})).await, ask);
        assert_eq!(check("delegate", object!({"provider":"other"})).await, ask);
        assert_eq!(check("delegate", object!({"model":"other"})).await, ask);
        permissions.update_user_permission("delegate", PermissionLevel::AskBefore);
        permissions.update_user_permission("load", PermissionLevel::NeverAllow);
        assert_eq!(check("delegate", object!({})).await, ask);
        assert_eq!(check("load", object!({})).await, InspectionAction::Deny);
        Ok(())
    }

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
