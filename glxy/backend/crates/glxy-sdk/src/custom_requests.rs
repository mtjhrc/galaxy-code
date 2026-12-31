use agent_client_protocol::JsonRpcRequest;
use agent_client_protocol::JsonRpcResponse;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use std::collections::HashMap;

/// Schema descriptor for a single custom method, produced by the
/// `#[custom_methods]` macro's generated `custom_method_schemas()` function.
///
/// `params_schema` / `response_schema` hold `$ref` pointers or inline schemas
/// produced by `SchemaGenerator::subschema_for`. All referenced types are
/// collected in the generator's `$defs` map.
///
/// `params_type_name` / `response_type_name` carry the Rust struct name so the
/// binary can key `$defs` entries and annotate them with `x-method` / `x-side`.
#[derive(Debug, Serialize)]
pub struct CustomMethodSchema {
    pub method: String,
    pub params_schema: Option<schemars::Schema>,
    pub params_type_name: Option<String>,
    pub response_schema: Option<schemars::Schema>,
    pub response_type_name: Option<String>,
}

/// Add an extension to an active session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/extensions/add", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct AddExtensionRequest {
    pub session_id: String,
    /// Extension configuration (Stdio, StreamableHttp, Platform, or Frontend).
    #[serde(default)]
    pub config: serde_json::Value,
}

/// Remove an extension from an active session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/extensions/remove", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct RemoveExtensionRequest {
    pub session_id: String,
    pub name: String,
}

/// List all tools available in a session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/tools", response = GetToolsResponse)]
#[serde(rename_all = "camelCase")]
pub struct GetToolsRequest {
    pub session_id: String,
}

/// Tools response.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct GetToolsResponse {
    /// Array of tool info objects with `name`, `description`, `parameters`, and optional `permission`.
    pub tools: Vec<serde_json::Value>,
}

/// Read a resource from an extension.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/resource/read", response = ReadResourceResponse)]
#[serde(rename_all = "camelCase")]
pub struct ReadResourceRequest {
    pub session_id: String,
    pub uri: String,
    pub extension_name: String,
}

/// Resource read response.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct ReadResourceResponse {
    /// The resource result from the extension (MCP ReadResourceResult).
    #[serde(default)]
    pub result: serde_json::Value,
}

/// Update the working directory for a session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/working_dir/update", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWorkingDirRequest {
    pub session_id: String,
    pub working_dir: String,
}

/// List configured extensions and any warnings.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/config/extensions", response = GetExtensionsResponse)]
pub struct GetExtensionsRequest {}

/// List configured extensions and any warnings.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct GetExtensionsResponse {
    /// Array of ExtensionEntry objects with `enabled` flag and config details.
    pub extensions: Vec<serde_json::Value>,
    pub warnings: Vec<String>,
}

/// Refresh the active provider's model list without changing the session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/session/models", response = ListModelsResponse)]
#[serde(rename_all = "camelCase")]
pub struct ListModelsRequest {
    pub session_id: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct ListModelsResponse {
    pub provider: String,
    pub current: String,
    pub models: Vec<String>,
}

/// Atomically update the provider for a live session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/session/provider/update", response = UpdateProviderResponse)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProviderRequest {
    pub session_id: String,
    pub provider: String,
    pub model: Option<String>,
    pub context_limit: Option<usize>,
    pub request_params: Option<HashMap<String, serde_json::Value>>,
}

/// Provider update response.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProviderResponse {
    /// Refreshed session config options after the provider/model change.
    pub config_options: Vec<serde_json::Value>,
}

/// Read a single non-secret config value.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/config/read", response = ReadConfigResponse)]
#[serde(rename_all = "camelCase")]
pub struct ReadConfigRequest {
    pub key: String,
}

/// Config read response.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct ReadConfigResponse {
    #[serde(default)]
    pub value: serde_json::Value,
}

/// Upsert a single non-secret config value.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/config/upsert", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct UpsertConfigRequest {
    pub key: String,
    pub value: serde_json::Value,
}

/// Remove a single non-secret config value.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/config/remove", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct RemoveConfigRequest {
    pub key: String,
}

/// Check whether a secret exists. Never returns the actual value.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/secret/check", response = CheckSecretResponse)]
#[serde(rename_all = "camelCase")]
pub struct CheckSecretRequest {
    pub key: String,
}

/// Secret check response.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct CheckSecretResponse {
    pub exists: bool,
}

/// Set a secret value (write-only).
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/secret/upsert", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSecretRequest {
    pub key: String,
    pub value: serde_json::Value,
}

/// Remove a secret.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/secret/remove", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct RemoveSecretRequest {
    pub key: String,
}

/// List providers available through goose, including the config-default sentinel.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/providers/list", response = ListProvidersResponse)]
pub struct ListProvidersRequest {}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderListEntry {
    pub id: String,
    pub label: String,
}

/// Provider list response.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct ListProvidersResponse {
    pub providers: Vec<ProviderListEntry>,
}

/// Archive a session (soft delete).
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/session/archive", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveSessionRequest {
    pub session_id: String,
}

/// Unarchive a previously archived session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/session/unarchive", response = EmptyResponse)]
#[serde(rename_all = "camelCase")]
pub struct UnarchiveSessionRequest {
    pub session_id: String,
}

/// Export a session as a JSON string.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/session/export", response = ExportSessionResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExportSessionRequest {
    pub session_id: String,
}

/// Export session response — raw JSON of the goose session with `conversation`.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct ExportSessionResponse {
    pub data: String,
}

/// Import a session from a JSON string.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_goose/session/import", response = ImportSessionResponse)]
pub struct ImportSessionRequest {
    pub data: String,
}

/// Import session response — metadata about the newly created session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct ImportSessionResponse {
    pub session_id: String,
    pub title: Option<String>,
    pub updated_at: Option<String>,
    pub message_count: u64,
}

/// Empty success response for operations that return no data.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct EmptyResponse {}

/// Attach an executor to one live session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/executor/connect", response = ExecutorConnectResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorConnectRequest {
    pub session_id: String,
    /// Absolute workspace on this executor. Defaults to the session working directory.
    pub root: Option<std::path::PathBuf>,
    /// Optional client-to-executor filesystem mappings.
    #[serde(default)]
    pub mounts: Vec<String>,
    /// Name to assign to this executor.
    pub name: String,
    /// URI of the executor socket. Supported: `unixstream:///path`.
    pub uri: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorConnectResponse {
    pub name: String,
    pub uri: String,
}

/// Detach a named executor and its descendants from one live session.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/executor/disconnect", response = ExecutorDisconnectResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorDisconnectRequest {
    pub session_id: String,
    /// Name of the executor to disconnect.
    pub name: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorDisconnectResponse {
    pub name: String,
}

/// List all currently connected executors.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/executor/list", response = ExecutorListResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorListRequest {
    pub session_id: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorListResponse {
    pub executors: Vec<ExecutorInfo>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorInfo {
    pub cwd: std::path::PathBuf,
    pub name: String,
    pub uri: String,
    /// Immutable connection ID, valid until detachment.
    pub executor: String,
    pub via: String,
}

/// Manage ephemeral MCP servers in a session's executor namespace.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/mcp", response = DynamicMcpResponse)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DynamicMcpRequest {
    pub session_id: String,
    pub action: DynamicMcpAction,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DynamicMcpAction {
    #[default]
    List,
    Connect {
        executor: String,
        name: String,
        endpoint: DynamicMcpEndpoint,
    },
    Disconnect {
        name: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "transport", rename_all = "lowercase", deny_unknown_fields)]
pub enum DynamicMcpEndpoint {
    Stdio {
        command: Vec<String>,
        workdir: Option<String>,
    },
    Http {
        url: String,
    },
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct DynamicMcpResponse {
    pub message: String,
}

/// ACP choices for a single model-requested executor attachment.
pub const CONNECT_ALLOW: &str = "connect_allow";
pub const CONNECT_ASK: &str = "connect_ask";

/// Approval for model operations on one live executor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutorPermission {
    #[default]
    Ask,
    Allow,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutorPermissionChange {
    pub executor: String,
    pub permission: ExecutorPermission,
}

/// Only ACP clients can set an override. Omit change to read the current list.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method="_glxy/executor/permissions", response=ExecutorPermissionsResponse)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutorPermissionsRequest {
    pub session_id: String,
    pub change: Option<ExecutorPermissionChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExecutorPermissionInfo {
    pub executor: String,
    pub name: String,
    pub root: String,
    pub via: String,
    pub permission: ExecutorPermission,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct ExecutorPermissionsResponse {
    pub executors: Vec<ExecutorPermissionInfo>,
}

/// Accept a single OpenSSH alias or user and host without command options.
pub fn valid_ssh_destination(destination: &str) -> bool {
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    match destination.split_once('@') {
        Some((user, host)) => valid(user) && valid(host),
        None => valid(destination),
    }
}

/// User-initiated attachment. The session server supervises the process.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/executor/start", response = ExecutorConnectResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorStartRequest {
    pub session_id: String,
    pub name: String,
    pub target: ExecutorStart,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ExecutorStart {
    Here(std::path::PathBuf),
    Ssh(String),
}

// The schema exporter needs an instance. Empty paths fail validation.
impl Default for ExecutorStart {
    fn default() -> Self {
        Self::Here(std::path::PathBuf::new())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/ssh/prompt", response = SshPromptResponse)]
#[serde(rename_all = "camelCase")]
pub struct SshPromptRequest {
    pub session_id: String,
    pub destination: String,
    pub prompt: String,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct SshPromptResponse {
    pub answer: String,
}

impl std::fmt::Debug for SshPromptResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SshPromptResponse(REDACTED)")
    }
}

/// Resolve and validate a directory on the selected executor.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/executor/cd", response = ExecutorChangeDirResponse)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorChangeDirRequest {
    pub session_id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
pub struct ExecutorChangeDirResponse {
    pub name: String,
    pub cwd: std::path::PathBuf,
}

/// Choose a safe delivery boundary for a running recipient.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MessageMode {
    /// Start a new turn when the current one finishes.
    #[default]
    Queue,
    /// Insert before the next inference, after outstanding tools return.
    Steer,
}

/// Address a child through its attached root without mutating ACP child sessions directly.
#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema, JsonRpcRequest)]
#[request(method = "_glxy/agent/message", response = AgentMessageResponse)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentMessageRequest {
    pub session_id: String,
    pub recipient_session_id: String,
    pub client_message_id: String,
    #[serde(default)]
    pub mode: MessageMode,
    pub content: Vec<agent_client_protocol::v1::schema::ContentBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessageResponse {
    pub message_id: String,
    pub status: String,
}

#[cfg(test)]
mod ssh_tests {
    use super::*;
    #[test]
    fn only_accepts_a_destination() {
        for valid in ["alice@othermachine.example", "my-box", "192.0.2.1"] {
            assert!(valid_ssh_destination(valid));
        }
        for invalid in [
            "",
            "-oProxyCommand=foo",
            "a@b@c",
            "a:password@host",
            "host command",
            "host\n",
            "@host",
            "host;echo",
        ] {
            assert!(!valid_ssh_destination(invalid));
        }
    }
}
