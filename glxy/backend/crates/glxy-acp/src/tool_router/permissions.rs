//! Approval follows a live route, independent of the model's tool vocabulary.
//! Only the ACP session owner may change it. Never reuse a grant by name.
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use glxy::agents::ToolCallContext;
use glxy_sdk::custom_requests::ExecutorPermission;
use glxy_sdk::custom_requests::ExecutorPermissionChange;
use glxy_sdk::custom_requests::ExecutorPermissionInfo;
use glxy_sdk::custom_requests::ExecutorPermissionsResponse;
use serde_json::json;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::Target;
use super::ToolRouter;

impl ToolRouter {
    pub(crate) async fn executor_permissions(
        &self,
        change: Option<ExecutorPermissionChange>,
    ) -> Result<ExecutorPermissionsResponse> {
        let routes = self.connections.routes.read().await;
        if let Some(change) = change {
            let target = routes
                .get(&change.executor)
                .context("Unknown or disconnected executor")?;
            *target.permission.write().unwrap() = change.permission;
        }
        let executors = routes
            .targets
            .iter()
            .map(|t| ExecutorPermissionInfo {
                executor: t.id.clone(),
                name: t.handle.name.clone(),
                root: t.root.display().to_string(),
                via: t.via.clone(),
                permission: *t.permission.read().unwrap(),
            })
            .collect();
        Ok(ExecutorPermissionsResponse { executors })
    }

    pub(super) async fn authorize(
        &self,
        ctx: &ToolCallContext,
        target: &Target,
        operation: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<std::path::PathBuf> {
        let cwd = target.cwd();
        ensure!(!cancel.is_cancelled(), "Operation cancelled");
        let permission = *target.permission.read().unwrap();
        if permission == ExecutorPermission::Ask {
            let title = format!("{operation} on {:?} ({})", target.handle.name, target.id);
            // Keep the host and operation visible even for shell commands.
            let input = json!({"executor":target.id,"root":target.root,"cwd":cwd,"arguments":args});
            tokio::select! {
                _=cancel.cancelled()=>anyhow::bail!("Operation cancelled"),
                outcome=self.request_approval(ctx,title,input)=>outcome?,
            }
        }
        let routes = self.connections.routes.read().await;
        ensure!(
            routes
                .get(&target.id)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), target))
                && target
                    .handle
                    .client
                    .connection_lifetime()
                    .has_changed()
                    .is_ok(),
            "Executor disconnected"
        );
        ensure!(
            permission == ExecutorPermission::Ask
                || *target.permission.read().unwrap() == permission,
            "Executor permission changed. Retry the operation."
        );
        Ok(cwd)
    }
}
