pub mod permission_confirmation;
pub mod permission_inspector;
pub mod permission_store;

pub use permission_confirmation::Permission;
pub use permission_confirmation::PermissionConfirmation;
pub use permission_inspector::PermissionInspector;
pub use permission_store::ToolPermissionStore;

use crate::conversation::message::ToolRequest;
use serde::Deserialize;
use serde::Serialize;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionCheckResult {
    pub approved: Vec<ToolRequest>,
    pub needs_approval: Vec<ToolRequest>,
    pub denied: Vec<ToolRequest>,
}
