use std::collections::HashMap;
use std::io::Error as IoError;
use std::io::ErrorKind;
use std::io::Result as IoResult;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use crate::AcpEvent;
use crate::RequestResult;
use crate::TypedRequestError;
use crate::request_method_name;
use galaxy_code_acp_protocol::ApprovalsReviewer;
use galaxy_code_acp_protocol::AskForApproval;
use galaxy_code_acp_protocol::ClientNotification;
use galaxy_code_acp_protocol::ClientRequest;
use galaxy_code_acp_protocol::CommandExecutionApprovalDecision;
use galaxy_code_acp_protocol::CommandExecutionRequestApprovalResponse;
use galaxy_code_acp_protocol::CommandExecutionSource;
use galaxy_code_acp_protocol::CommandExecutionStatus;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_acp_protocol::Model as AppServerModel;
use galaxy_code_acp_protocol::ModelListResponse;
use galaxy_code_acp_protocol::ReadOnlyAccess;
use galaxy_code_acp_protocol::ReasoningEffortOption;
use galaxy_code_acp_protocol::RequestId;
use galaxy_code_acp_protocol::Result as JsonRpcResult;
use galaxy_code_acp_protocol::SandboxPolicy;
use galaxy_code_acp_protocol::ServerNotification;
use galaxy_code_acp_protocol::SkillsListResponse;
use galaxy_code_acp_protocol::Thread;
use galaxy_code_acp_protocol::ThreadBackgroundTerminalsCleanResponse;
use galaxy_code_acp_protocol::ThreadCompactStartResponse;
use galaxy_code_acp_protocol::ThreadForkResponse;
use galaxy_code_acp_protocol::ThreadItem;
use galaxy_code_acp_protocol::ThreadListResponse;
use galaxy_code_acp_protocol::ThreadLoadedListResponse;
use galaxy_code_acp_protocol::ThreadReadResponse;
use galaxy_code_acp_protocol::ThreadRealtimeAppendAudioResponse;
use galaxy_code_acp_protocol::ThreadRealtimeAppendTextResponse;
use galaxy_code_acp_protocol::ThreadRealtimeStartResponse;
use galaxy_code_acp_protocol::ThreadRealtimeStopResponse;
use galaxy_code_acp_protocol::ThreadResumeResponse;
use galaxy_code_acp_protocol::ThreadSetNameResponse;
use galaxy_code_acp_protocol::ThreadShellCommandResponse;
use galaxy_code_acp_protocol::ThreadStartResponse;
use galaxy_code_acp_protocol::ThreadStatus;
use galaxy_code_acp_protocol::ThreadUnsubscribeResponse;
use galaxy_code_acp_protocol::Turn;
use galaxy_code_acp_protocol::TurnCompletedNotification;
use galaxy_code_acp_protocol::TurnInterruptResponse;
use galaxy_code_acp_protocol::TurnStartResponse;
use galaxy_code_acp_protocol::TurnStartedNotification;
use galaxy_code_acp_protocol::TurnSteerResponse;
use galaxy_code_acp_protocol::UserInput as AppServerUserInput;
use galaxy_code_protocol::openai_models::ReasoningEffort;
use galaxy_code_protocol::openai_models::default_input_modalities;
use galaxy_code_protocol::protocol::SessionSource;
use sacp::Client;
use sacp::ConnectionTo;
use sacp::schema::ContentBlock;
use sacp::schema::InitializeRequest;
use sacp::schema::InitializeResponse;
use sacp::schema::NewSessionRequest;
use sacp::schema::PermissionOptionKind;
use sacp::schema::PromptResponse;
use sacp::schema::ProtocolVersion;
use sacp::schema::RequestPermissionOutcome;
use sacp::schema::RequestPermissionRequest;
use sacp::schema::RequestPermissionResponse;
use sacp::schema::SelectedPermissionOutcome;
use sacp::schema::SessionConfigKind;
use sacp::schema::SessionConfigOption;
use sacp::schema::SessionConfigSelectOption;
use sacp::schema::SessionConfigSelectOptions;
use sacp::schema::SessionConfigValueId;
use sacp::schema::SessionNotification;
use sacp::schema::SessionUpdate;
use sacp::schema::SetSessionConfigOptionRequest;
use sacp::schema::SetSessionConfigOptionResponse;
use sacp::schema::SetSessionModeRequest;
use sacp::schema::SetSessionModeResponse;
use sacp::schema::StopReason;
use sacp::schema::TextContent;
use serde::de::DeserializeOwned;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_util::compat::TokioAsyncReadCompatExt;
use tokio_util::compat::TokioAsyncWriteCompatExt;
use tracing::warn;
use uuid::Uuid;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct GooseAcpPermissionRequest {
    pub request_id: RequestId,
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub title: Option<String>,
    pub raw_input: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy)]
pub enum GooseAcpPermissionDecision {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct GooseAcpConnectArgs {
    pub socket_path: PathBuf,
    pub client_name: String,
    pub client_version: String,
    pub channel_capacity: usize,
}

enum GooseClientCommand {
    Request {
        request: Box<ClientRequest>,
        response_tx: oneshot::Sender<IoResult<RequestResult>>,
    },
    Notify {
        _notification: ClientNotification,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    ResolveServerRequest {
        request_id: RequestId,
        result: JsonRpcResult,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    ResolvePermissionRequest {
        request_id: RequestId,
        decision: GooseAcpPermissionDecision,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    RejectServerRequest {
        request_id: RequestId,
        error: JSONRPCErrorError,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    Shutdown {
        response_tx: oneshot::Sender<IoResult<()>>,
    },
}

#[derive(Clone)]
pub struct GooseAcpRequestHandle {
    command_tx: mpsc::Sender<GooseClientCommand>,
}

pub struct GooseAcpClient {
    command_tx: mpsc::Sender<GooseClientCommand>,
    event_rx: mpsc::Receiver<AcpEvent>,
    worker_handle: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct GooseSessionState {
    current_session_id: Option<String>,
    current_turn_id: Option<String>,
    current_cwd: Option<PathBuf>,
    known_threads: HashMap<String, Thread>,
    pending_permissions: HashMap<String, PendingPermissionRequest>,
}

struct PendingPermissionRequest {
    request: RequestPermissionRequest,
    response_tx: oneshot::Sender<RequestPermissionResponse>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PermissionDecision {
    AllowAlways,
    AllowOnce,
    RejectOnce,
    Cancel,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

fn thread_from_session(
    session_id: impl Into<String>,
    cwd: impl Into<PathBuf>,
    title: Option<String>,
    model_provider: impl Into<String>,
) -> Thread {
    Thread {
        id: session_id.into(),
        forked_from_id: None,
        preview: title.clone().unwrap_or_default(),
        ephemeral: false,
        model_provider: model_provider.into(),
        created_at: now_unix_secs(),
        updated_at: now_unix_secs(),
        status: ThreadStatus::Idle,
        path: None,
        cwd: cwd.into(),
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        source: SessionSource::Cli.into(),
        agent_nickname: None,
        agent_role: None,
        git_info: None,
        name: title,
        turns: Vec::new(),
    }
}

fn thread_item_from_prompt(prompt: &[AppServerUserInput]) -> Vec<AppServerUserInput> {
    let mut content = Vec::new();
    for block in prompt {
        match block {
            AppServerUserInput::Text { text, .. } => content.push(AppServerUserInput::Text {
                text: text.clone(),
                text_elements: Vec::new(),
            }),
            AppServerUserInput::Image { url } => {
                content.push(AppServerUserInput::Image { url: url.clone() })
            }
            AppServerUserInput::LocalImage { path } => {
                content.push(AppServerUserInput::LocalImage { path: path.clone() })
            }
            AppServerUserInput::Skill { name, path } => content.push(AppServerUserInput::Skill {
                name: name.clone(),
                path: path.clone(),
            }),
            AppServerUserInput::Mention { name, path } => {
                content.push(AppServerUserInput::Mention {
                    name: name.clone(),
                    path: path.clone(),
                })
            }
        }
    }
    content
}

fn turn_from_prompt(prompt: &[AppServerUserInput]) -> Turn {
    let content = thread_item_from_prompt(prompt);
    Turn {
        id: Uuid::new_v4().to_string(),
        items: if content.is_empty() {
            Vec::new()
        } else {
            vec![ThreadItem::UserMessage {
                id: Uuid::new_v4().to_string(),
                content,
            }]
        },
        status: galaxy_code_acp_protocol::TurnStatus::InProgress,
        error: None,
    }
}

fn default_approval_policy() -> AskForApproval {
    AskForApproval::OnRequest
}

fn default_approvals_reviewer() -> ApprovalsReviewer {
    ApprovalsReviewer::User
}

fn default_sandbox_policy() -> SandboxPolicy {
    SandboxPolicy::WorkspaceWrite {
        writable_roots: Vec::new(),
        read_only_access: ReadOnlyAccess::FullAccess,
        network_access: false,
        exclude_tmpdir_env_var: false,
        exclude_slash_tmp: false,
    }
}

fn goose_mode_id_for_policy(policy: Option<AskForApproval>) -> &'static str {
    match policy {
        Some(AskForApproval::Never) => "auto",
        _ => "approve",
    }
}

async fn create_session(
    cx: &ConnectionTo<sacp::Agent>,
    cwd: &std::path::Path,
    approval_policy: Option<AskForApproval>,
) -> IoResult<sacp::schema::NewSessionResponse> {
    let session: sacp::schema::NewSessionResponse = cx
        .send_request(NewSessionRequest::new(cwd).mcp_servers(Vec::new()))
        .block_task()
        .await
        .map_err(|err| request_error(format!("goose new session request failed: {err}")))?;
    let _: SetSessionModeResponse = cx
        .send_request(SetSessionModeRequest::new(
            session.session_id.clone(),
            goose_mode_id_for_policy(approval_policy).to_string(),
        ))
        .block_task()
        .await
        .map_err(|err| request_error(format!("goose set session mode failed: {err}")))?;
    Ok(session)
}

async fn set_session_config_option(
    cx: &ConnectionTo<sacp::Agent>,
    session_id: impl Into<String>,
    config_id: impl Into<String>,
    value: impl Into<String>,
) -> IoResult<Vec<SessionConfigOption>> {
    let session_id = session_id.into();
    let config_id = config_id.into();
    let config_id_for_err = config_id.clone();
    let value = value.into();
    let response: SetSessionConfigOptionResponse = cx
        .send_request(SetSessionConfigOptionRequest::new(
            session_id,
            config_id,
            SessionConfigValueId::new(value),
        ))
        .block_task()
        .await
        .map_err(|err| {
            request_error(format!(
                "goose set session config option `{config_id_for_err}` failed: {err}"
            ))
        })?;
    Ok(response.config_options)
}

fn session_config_select_value(config_options: &[SessionConfigOption], id: &str) -> Option<String> {
    config_options.iter().find_map(|option| {
        if option.id.to_string() != id {
            return None;
        }
        let SessionConfigKind::Select(select) = &option.kind else {
            return None;
        };
        Some(select.current_value.to_string())
    })
}

fn session_config_select_options(
    config_options: &[SessionConfigOption],
    id: &str,
) -> Vec<SessionConfigSelectOption> {
    config_options
        .iter()
        .find_map(|option| {
            if option.id.to_string() != id {
                return None;
            }
            let SessionConfigKind::Select(select) = &option.kind else {
                return None;
            };
            Some(match &select.options {
                SessionConfigSelectOptions::Ungrouped(options) => options.clone(),
                SessionConfigSelectOptions::Grouped(groups) => groups
                    .iter()
                    .flat_map(|group| group.options.iter())
                    .cloned()
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
        })
        .unwrap_or_default()
}

fn session_provider_from_response(session: &sacp::schema::NewSessionResponse) -> String {
    normalized_provider_id(
        session_config_select_value(session.config_options.as_deref().unwrap_or(&[]), "provider")
            .unwrap_or_default(),
    )
}

fn normalized_provider_id(provider_id: String) -> String {
    if provider_id == "goose" {
        String::new()
    } else {
        provider_id
    }
}

fn model_list_response_from_config(
    provider_id: &str,
    config_options: &[SessionConfigOption],
) -> ModelListResponse {
    let provider_id = if provider_id == "goose" {
        ""
    } else {
        provider_id
    };
    let current_model_id = session_config_select_value(config_options, "model").unwrap_or_default();
    let model_options = session_config_select_options(config_options, "model");
    let data = model_options
        .into_iter()
        .map(|model| {
            let model_id = model.value.to_string();
            let display_name = if provider_id.is_empty() {
                model_id.clone()
            } else {
                format!("{provider_id}/{model_id}")
            };
            AppServerModel {
                id: display_name.clone(),
                model: model_id,
                upgrade: None,
                upgrade_info: None,
                availability_nux: None,
                display_name,
                description: model.description.unwrap_or_default(),
                hidden: false,
                supported_reasoning_efforts: vec![ReasoningEffortOption {
                    reasoning_effort: ReasoningEffort::Medium,
                    description: "Default".to_string(),
                }],
                default_reasoning_effort: ReasoningEffort::Medium,
                input_modalities: default_input_modalities(),
                supports_personality: false,
                is_default: model.value.to_string() == current_model_id,
            }
        })
        .collect();

    ModelListResponse {
        data,
        next_cursor: None,
    }
}

fn sandbox_policy_from_mode(mode: Option<galaxy_code_acp_protocol::SandboxMode>) -> SandboxPolicy {
    match mode {
        Some(galaxy_code_acp_protocol::SandboxMode::ReadOnly) => SandboxPolicy::ReadOnly {
            access: ReadOnlyAccess::FullAccess,
            network_access: false,
        },
        Some(galaxy_code_acp_protocol::SandboxMode::WorkspaceWrite) => default_sandbox_policy(),
        Some(galaxy_code_acp_protocol::SandboxMode::DangerFullAccess) => {
            SandboxPolicy::DangerFullAccess
        }
        None => default_sandbox_policy(),
    }
}

fn permission_decision_from_command_decision(
    decision: CommandExecutionApprovalDecision,
) -> PermissionDecision {
    match decision {
        CommandExecutionApprovalDecision::Accept => PermissionDecision::AllowOnce,
        CommandExecutionApprovalDecision::AcceptForSession => PermissionDecision::AllowAlways,
        CommandExecutionApprovalDecision::AcceptWithExecpolicyAmendment { .. }
        | CommandExecutionApprovalDecision::ApplyNetworkPolicyAmendment { .. } => {
            PermissionDecision::AllowOnce
        }
        CommandExecutionApprovalDecision::Decline => PermissionDecision::RejectOnce,
        CommandExecutionApprovalDecision::Cancel => PermissionDecision::Cancel,
    }
}

fn permission_decision_from_acp_decision(
    decision: GooseAcpPermissionDecision,
) -> PermissionDecision {
    match decision {
        GooseAcpPermissionDecision::AllowOnce => PermissionDecision::AllowOnce,
        GooseAcpPermissionDecision::AllowAlways => PermissionDecision::AllowAlways,
        GooseAcpPermissionDecision::RejectOnce => PermissionDecision::RejectOnce,
        GooseAcpPermissionDecision::Cancel => PermissionDecision::Cancel,
    }
}

fn acp_permission_response(
    request: &RequestPermissionRequest,
    decision: PermissionDecision,
) -> RequestPermissionResponse {
    let selected_id = match decision {
        PermissionDecision::AllowAlways => request
            .options
            .iter()
            .find(|opt| opt.kind == PermissionOptionKind::AllowAlways)
            .or_else(|| {
                request
                    .options
                    .iter()
                    .find(|opt| opt.kind == PermissionOptionKind::AllowOnce)
            }),
        PermissionDecision::AllowOnce => request
            .options
            .iter()
            .find(|opt| opt.kind == PermissionOptionKind::AllowOnce)
            .or_else(|| {
                request
                    .options
                    .iter()
                    .find(|opt| opt.kind == PermissionOptionKind::AllowAlways)
            }),
        PermissionDecision::RejectOnce => request
            .options
            .iter()
            .find(|opt| opt.kind == PermissionOptionKind::RejectOnce)
            .or_else(|| {
                request
                    .options
                    .iter()
                    .find(|opt| opt.kind == PermissionOptionKind::RejectAlways)
            }),
        PermissionDecision::Cancel => None,
    };

    match selected_id {
        Some(option) => RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
            SelectedPermissionOutcome::new(option.option_id.clone()),
        )),
        None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
    }
}

fn request_error(message: impl Into<String>) -> IoError {
    IoError::new(ErrorKind::InvalidInput, message.into())
}

fn acp_event_for_session_update(
    state: &GooseSessionState,
    notification: &SessionNotification,
) -> Option<AcpEvent> {
    let thread_id = notification.session_id.0.to_string();
    let turn_id = state
        .current_turn_id
        .clone()
        .unwrap_or_else(|| thread_id.clone());
    let item_id = match &notification.update {
        SessionUpdate::ToolCall(tool_call) => tool_call.tool_call_id.0.to_string(),
        SessionUpdate::ToolCallUpdate(update) => update.tool_call_id.0.to_string(),
        _ => Uuid::new_v4().to_string(),
    };

    let event = match &notification.update {
        SessionUpdate::AgentMessageChunk(chunk) => {
            let delta = match &chunk.content {
                sacp::schema::ContentBlock::Text(text) => text.text.clone(),
                _ => String::new(),
            };
            Some(ServerNotification::AgentMessageDelta(
                galaxy_code_acp_protocol::AgentMessageDeltaNotification {
                    thread_id,
                    turn_id,
                    item_id,
                    delta,
                },
            ))
        }
        SessionUpdate::AgentThoughtChunk(chunk) => {
            let delta = match &chunk.content {
                sacp::schema::ContentBlock::Text(text) => text.text.clone(),
                _ => String::new(),
            };
            Some(ServerNotification::ReasoningTextDelta(
                galaxy_code_acp_protocol::ReasoningTextDeltaNotification {
                    thread_id,
                    turn_id,
                    item_id,
                    delta,
                    content_index: 0,
                },
            ))
        }
        SessionUpdate::Plan(plan) => Some(ServerNotification::PlanDelta(
            galaxy_code_acp_protocol::PlanDeltaNotification {
                thread_id,
                turn_id,
                item_id,
                delta: format!("{plan:?}"),
            },
        )),
        SessionUpdate::ToolCall(tool_call) => Some(ServerNotification::ItemStarted(
            galaxy_code_acp_protocol::ItemStartedNotification {
                thread_id,
                turn_id,
                item: galaxy_code_acp_protocol::ThreadItem::CommandExecution {
                    id: item_id,
                    command: tool_call.title.clone(),
                    cwd: state
                        .current_cwd
                        .clone()
                        .unwrap_or_else(|| PathBuf::from(".")),
                    process_id: None,
                    source: CommandExecutionSource::Agent,
                    status: CommandExecutionStatus::InProgress,
                    command_actions: Vec::new(),
                    aggregated_output: None,
                    exit_code: None,
                    duration_ms: None,
                },
            },
        )),
        SessionUpdate::ToolCallUpdate(update) => {
            let delta = update
                .fields
                .raw_output
                .as_ref()
                .and_then(|value| value.as_str().map(ToOwned::to_owned))
                .or_else(|| update.fields.title.clone())
                .unwrap_or_default();
            Some(ServerNotification::CommandExecutionOutputDelta(
                galaxy_code_acp_protocol::CommandExecutionOutputDeltaNotification {
                    thread_id,
                    turn_id,
                    item_id,
                    delta,
                },
            ))
        }
        SessionUpdate::CurrentModeUpdate(update) => Some(ServerNotification::ThreadStatusChanged(
            galaxy_code_acp_protocol::ThreadStatusChangedNotification {
                thread_id,
                status: galaxy_code_acp_protocol::ThreadStatus::Active {
                    active_flags: if update.current_mode_id.0.as_ref().is_empty() {
                        Vec::new()
                    } else {
                        vec![galaxy_code_acp_protocol::ThreadActiveFlag::WaitingOnApproval]
                    },
                },
            },
        )),
        SessionUpdate::ConfigOptionUpdate(_) => None,
        SessionUpdate::AvailableCommandsUpdate(_) => None,
        SessionUpdate::SessionInfoUpdate(_) => None,
        SessionUpdate::UserMessageChunk(_) => None,
        _ => None,
    }?;

    Some(AcpEvent::ServerNotification(event))
}

async fn resolve_pending_permission(
    state: &Arc<tokio::sync::Mutex<GooseSessionState>>,
    request_id: RequestId,
    result: JsonRpcResult,
) -> IoResult<()> {
    let mut guard = state.lock().await;
    let Some(pending) = guard.pending_permissions.remove(&request_id.to_string()) else {
        return Err(request_error(format!(
            "unknown goose permission request `{request_id}`"
        )));
    };
    let command_response: CommandExecutionRequestApprovalResponse = serde_json::from_value(result)
        .map_err(|err| {
            request_error(format!(
                "failed to decode goose permission resolution for `{request_id}`: {err}"
            ))
        })?;
    let decision = permission_decision_from_command_decision(command_response.decision);
    let response = acp_permission_response(&pending.request, decision);
    pending
        .response_tx
        .send(response)
        .map_err(|_| request_error("goose permission responder dropped"))?;
    Ok(())
}

async fn resolve_pending_permission_with_decision(
    state: &Arc<tokio::sync::Mutex<GooseSessionState>>,
    request_id: RequestId,
    decision: GooseAcpPermissionDecision,
) -> IoResult<()> {
    let mut guard = state.lock().await;
    let Some(pending) = guard.pending_permissions.remove(&request_id.to_string()) else {
        return Err(request_error(format!(
            "unknown goose permission request `{request_id}`"
        )));
    };
    let response = acp_permission_response(
        &pending.request,
        permission_decision_from_acp_decision(decision),
    );
    pending
        .response_tx
        .send(response)
        .map_err(|_| request_error("goose permission responder dropped"))?;
    Ok(())
}

async fn reject_pending_permission(
    state: &Arc<tokio::sync::Mutex<GooseSessionState>>,
    request_id: RequestId,
    error: JSONRPCErrorError,
) -> IoResult<()> {
    let mut guard = state.lock().await;
    let Some(pending) = guard.pending_permissions.remove(&request_id.to_string()) else {
        return Err(request_error(format!(
            "unknown goose permission request `{request_id}`"
        )));
    };
    warn!(
        code = error.code,
        message = %error.message,
        "rejecting goose permission request"
    );
    let response = acp_permission_response(&pending.request, PermissionDecision::Cancel);
    pending
        .response_tx
        .send(response)
        .map_err(|_| request_error("goose permission responder dropped"))?;
    Ok(())
}

async fn handle_goose_request(
    cx: &ConnectionTo<sacp::Agent>,
    state: &Arc<tokio::sync::Mutex<GooseSessionState>>,
    event_tx: &mpsc::Sender<AcpEvent>,
    _request_id: RequestId,
    method: String,
    request: ClientRequest,
) -> IoResult<RequestResult> {
    match method.as_str() {
        // TODO: goose-acp server needs to implement model/list endpoint - return models from Goose registry
        "model/list" => {
            let ClientRequest::ModelList { .. } = request else {
                return Err(request_error("model/list request shape mismatch"));
            };
            let cwd = {
                let guard = state.lock().await;
                guard
                    .current_cwd
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("."))
            };
            let session = create_session(cx, cwd.as_path(), None).await?;
            let config_options = session.config_options.as_deref().unwrap_or(&[]);
            let provider = session_provider_from_response(&session);
            let response = model_list_response_from_config(&provider, config_options);
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/start" => {
            let ClientRequest::ThreadStart { params, .. } = request else {
                return Err(request_error("thread/start request shape mismatch"));
            };

            let cwd = params
                .cwd
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let new_session = create_session(cx, cwd.as_path(), params.approval_policy).await?;
            let session_id = new_session.session_id.to_string();
            let mut config_options = new_session.config_options.clone().unwrap_or_default();
            if let Some(provider) = params.model_provider.as_deref() {
                config_options = set_session_config_option(
                    cx,
                    session_id.clone(),
                    "provider",
                    provider.to_string(),
                )
                .await?;
            }
            if let Some(model) = params.model.as_deref() {
                config_options =
                    set_session_config_option(cx, session_id.clone(), "model", model.to_string())
                        .await?;
            }
            let provider = normalized_provider_id(
                session_config_select_value(&config_options, "provider")
                    .unwrap_or_else(|| session_provider_from_response(&new_session)),
            );
            let thread = thread_from_session(session_id, cwd.clone(), None, provider.clone());
            {
                let mut guard = state.lock().await;
                guard.current_session_id = Some(thread.id.clone());
                guard.current_turn_id = None;
                guard.current_cwd = Some(cwd.clone());
                guard
                    .known_threads
                    .insert(thread.id.clone(), thread.clone());
            }
            let response = ThreadStartResponse {
                thread: thread.clone(),
                model: session_config_select_value(&config_options, "model").unwrap_or_default(),
                model_provider: provider,
                service_tier: params.service_tier.flatten(),
                cwd: cwd.clone(),
                approval_policy: params
                    .approval_policy
                    .unwrap_or_else(default_approval_policy),
                approvals_reviewer: params
                    .approvals_reviewer
                    .unwrap_or_else(default_approvals_reviewer),
                sandbox: sandbox_policy_from_mode(params.sandbox),
                reasoning_effort: None,
            };
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/resume" => {
            let ClientRequest::ThreadResume { params, .. } = request else {
                return Err(request_error("thread/resume request shape mismatch"));
            };
            let cwd = params
                .cwd
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let new_session = create_session(cx, cwd.as_path(), params.approval_policy).await?;
            let session_id = new_session.session_id.to_string();
            let mut config_options = new_session.config_options.clone().unwrap_or_default();
            if let Some(provider) = params.model_provider.as_deref() {
                config_options = set_session_config_option(
                    cx,
                    session_id.clone(),
                    "provider",
                    provider.to_string(),
                )
                .await?;
            }
            if let Some(model) = params.model.as_deref() {
                config_options =
                    set_session_config_option(cx, session_id.clone(), "model", model.to_string())
                        .await?;
            }
            let provider = normalized_provider_id(
                session_config_select_value(&config_options, "provider")
                    .unwrap_or_else(|| session_provider_from_response(&new_session)),
            );
            let thread = thread_from_session(session_id, cwd.clone(), None, provider.clone());
            {
                let mut guard = state.lock().await;
                guard.current_session_id = Some(thread.id.clone());
                guard.current_turn_id = Some(Uuid::new_v4().to_string());
                guard.current_cwd = Some(cwd.clone());
                guard
                    .known_threads
                    .insert(thread.id.clone(), thread.clone());
            }
            let response = ThreadResumeResponse {
                thread: thread.clone(),
                model: session_config_select_value(&config_options, "model").unwrap_or_default(),
                model_provider: provider,
                service_tier: params.service_tier.flatten(),
                cwd,
                approval_policy: params
                    .approval_policy
                    .unwrap_or_else(default_approval_policy),
                approvals_reviewer: params
                    .approvals_reviewer
                    .unwrap_or_else(default_approvals_reviewer),
                sandbox: sandbox_policy_from_mode(params.sandbox),
                reasoning_effort: None,
            };
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/fork" => {
            let ClientRequest::ThreadFork { params, .. } = request else {
                return Err(request_error("thread/fork request shape mismatch"));
            };
            let cwd = params
                .cwd
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let new_session = create_session(cx, cwd.as_path(), params.approval_policy).await?;
            let session_id = new_session.session_id.to_string();
            let mut config_options = new_session.config_options.clone().unwrap_or_default();
            if let Some(provider) = params.model_provider.as_deref() {
                config_options = set_session_config_option(
                    cx,
                    session_id.clone(),
                    "provider",
                    provider.to_string(),
                )
                .await?;
            }
            if let Some(model) = params.model.as_deref() {
                config_options =
                    set_session_config_option(cx, session_id.clone(), "model", model.to_string())
                        .await?;
            }
            let provider = normalized_provider_id(
                session_config_select_value(&config_options, "provider")
                    .unwrap_or_else(|| session_provider_from_response(&new_session)),
            );
            let thread = thread_from_session(session_id, cwd.clone(), None, provider.clone());
            {
                let mut guard = state.lock().await;
                guard.current_session_id = Some(thread.id.clone());
                guard.current_turn_id = Some(Uuid::new_v4().to_string());
                guard.current_cwd = Some(cwd.clone());
                guard
                    .known_threads
                    .insert(thread.id.clone(), thread.clone());
            }
            let response = ThreadForkResponse {
                thread: thread.clone(),
                model: session_config_select_value(&config_options, "model").unwrap_or_default(),
                model_provider: provider,
                service_tier: params.service_tier.flatten(),
                cwd,
                approval_policy: params
                    .approval_policy
                    .unwrap_or_else(default_approval_policy),
                approvals_reviewer: params
                    .approvals_reviewer
                    .unwrap_or_else(default_approvals_reviewer),
                sandbox: sandbox_policy_from_mode(params.sandbox),
                reasoning_effort: None,
            };
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/list" => {
            let guard = state.lock().await;
            let mut data = guard.known_threads.values().cloned().collect::<Vec<_>>();
            data.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            let response = ThreadListResponse {
                data,
                next_cursor: None,
            };
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/loaded/list" => {
            let guard = state.lock().await;
            let response = ThreadLoadedListResponse {
                data: guard.known_threads.keys().cloned().collect(),
                next_cursor: None,
            };
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/read" => {
            let ClientRequest::ThreadRead { params, .. } = request else {
                return Err(request_error("thread/read request shape mismatch"));
            };
            let guard = state.lock().await;
            let thread = guard
                .known_threads
                .get(&params.thread_id)
                .cloned()
                .unwrap_or_else(|| thread_from_session(params.thread_id.clone(), ".", None, ""));
            Ok(Ok(serde_json::to_value(ThreadReadResponse { thread })
                .map_err(|err| request_error(err.to_string()))?))
        }
        "turn/start" => {
            let ClientRequest::TurnStart { params, .. } = request else {
                return Err(request_error("turn/start request shape mismatch"));
            };
            let turn = turn_from_prompt(&params.input);
            let session_id = {
                let mut guard = state.lock().await;
                if let Some(session_id) = guard.current_session_id.clone() {
                    session_id
                } else {
                    let cwd = params.cwd.clone().unwrap_or_else(|| PathBuf::from("."));
                    let new_session =
                        create_session(cx, cwd.as_path(), params.approval_policy).await?;
                    let session_id = new_session.session_id.0.to_string();
                    guard.current_session_id = Some(session_id.clone());
                    guard.current_cwd = Some(cwd);
                    session_id
                }
            };
            if let Some(model) = params.model.as_deref() {
                set_session_config_option(cx, session_id.clone(), "model", model.to_string())
                    .await?;
            }
            if let Err(err) = event_tx
                .send(AcpEvent::ServerNotification(
                    ServerNotification::TurnStarted(TurnStartedNotification {
                        thread_id: session_id.clone(),
                        turn: turn.clone(),
                    }),
                ))
                .await
            {
                warn!("failed to forward goose turn start notification: {err}");
            }
            {
                let mut guard = state.lock().await;
                guard.current_turn_id = Some(turn.id.clone());
                if let Some(cwd) = params.cwd.clone() {
                    guard.current_cwd = Some(cwd);
                }
            }

            let prompt_request = sacp::schema::PromptRequest::new(
                session_id.clone(),
                params
                    .input
                    .iter()
                    .map(|input| match input {
                        AppServerUserInput::Text { text, .. } => {
                            ContentBlock::Text(TextContent::new(text.clone()))
                        }
                        AppServerUserInput::Image { url } => {
                            ContentBlock::Text(TextContent::new(url.clone()))
                        }
                        AppServerUserInput::LocalImage { path } => {
                            ContentBlock::Text(TextContent::new(path.to_string_lossy().to_string()))
                        }
                        AppServerUserInput::Skill { name, path } => ContentBlock::Text(
                            TextContent::new(format!("{name} ({})", path.display())),
                        ),
                        AppServerUserInput::Mention { name, path } => {
                            ContentBlock::Text(TextContent::new(format!("{name} ({path})")))
                        }
                    })
                    .collect(),
            );
            let event_tx_for_task = event_tx.clone();
            let state_for_task = state.clone();
            let session_id_for_task = session_id.clone();
            let turn_for_task = turn.clone();
            let cx_for_task = cx.clone();
            cx.spawn(async move {
                let completion_result: IoResult<Turn> = async {
                    let prompt_response: PromptResponse = cx_for_task
                        .send_request(prompt_request)
                        .block_task()
                        .await
                        .map_err(|err| {
                            request_error(format!("goose prompt request failed: {err}"))
                        })?;
                    let status = match prompt_response.stop_reason {
                        StopReason::Cancelled => galaxy_code_acp_protocol::TurnStatus::Interrupted,
                        StopReason::EndTurn => galaxy_code_acp_protocol::TurnStatus::Completed,
                        _ => galaxy_code_acp_protocol::TurnStatus::Completed,
                    };
                    Ok(Turn {
                        status,
                        ..turn_for_task.clone()
                    })
                }
                .await;

                match completion_result {
                    Ok(completed_turn) => {
                        if let Err(err) = event_tx_for_task
                            .send(AcpEvent::ServerNotification(
                                ServerNotification::TurnCompleted(TurnCompletedNotification {
                                    thread_id: session_id_for_task.clone(),
                                    turn: completed_turn,
                                }),
                            ))
                            .await
                        {
                            warn!("failed to forward goose turn completion notification: {err}");
                        }
                    }
                    Err(err) => {
                        {
                            let mut guard = state_for_task.lock().await;
                            guard.current_turn_id = None;
                        }
                        let failed_turn = Turn {
                            status: galaxy_code_acp_protocol::TurnStatus::Failed,
                            error: Some(galaxy_code_acp_protocol::TurnError {
                                message: err.to_string(),
                                galaxy_code_error_info: None,
                                additional_details: None,
                            }),
                            ..turn_for_task.clone()
                        };
                        if let Err(send_err) = event_tx_for_task
                            .send(AcpEvent::ServerNotification(
                                ServerNotification::TurnCompleted(TurnCompletedNotification {
                                    thread_id: session_id_for_task,
                                    turn: failed_turn,
                                }),
                            ))
                            .await
                        {
                            warn!("failed to forward goose turn failure notification: {send_err}");
                        }
                    }
                }

                Ok::<(), sacp::Error>(())
            })
            .map_err(|err| request_error(format!("failed to spawn goose prompt task: {err}")))?;

            Ok(Ok(serde_json::to_value(TurnStartResponse { turn })
                .map_err(|err| request_error(err.to_string()))?))
        }
        "turn/interrupt" => Ok(Ok(serde_json::to_value(TurnInterruptResponse {})
            .map_err(|err| request_error(err.to_string()))?)),
        "turn/steer" => Ok(Ok(serde_json::to_value(TurnSteerResponse {
            turn_id: String::new(),
        })
        .map_err(|err| request_error(err.to_string()))?)),
        "thread/name/set" => Ok(Ok(serde_json::to_value(ThreadSetNameResponse {})
            .map_err(|err| request_error(err.to_string()))?)),
        "thread/unsubscribe" => Ok(Ok(serde_json::to_value(ThreadUnsubscribeResponse {
            status: galaxy_code_acp_protocol::ThreadUnsubscribeStatus::Unsubscribed,
        })
        .map_err(|err| request_error(err.to_string()))?)),
        "thread/compact/start" => Ok(Ok(serde_json::to_value(ThreadCompactStartResponse {})
            .map_err(|err| request_error(err.to_string()))?)),
        "thread/shellCommand" => Ok(Ok(serde_json::to_value(ThreadShellCommandResponse {})
            .map_err(|err| request_error(err.to_string()))?)),
        "thread/backgroundTerminals/clean" => Ok(Ok(serde_json::to_value(
            ThreadBackgroundTerminalsCleanResponse {},
        )
        .map_err(|err| request_error(err.to_string()))?)),
        "thread/rollback" => Ok(Err(JSONRPCErrorError {
            code: -32601,
            message: "thread/rollback is not supported on goose backend yet".to_string(),
            data: None,
        })),
        "skills/list" => Ok(Ok(serde_json::to_value(SkillsListResponse {
            data: Vec::new(),
        })
        .map_err(|err| request_error(err.to_string()))?)),
        "config/batchWrite" => Ok(Err(JSONRPCErrorError {
            code: -32601,
            message: "config/batchWrite is not supported on goose backend yet".to_string(),
            data: None,
        })),
        "thread/realtime/start" => Ok(Ok(serde_json::to_value(ThreadRealtimeStartResponse {})
            .map_err(|err| request_error(err.to_string()))?)),
        "thread/realtime/appendAudio" => Ok(Ok(serde_json::to_value(
            ThreadRealtimeAppendAudioResponse {},
        )
        .map_err(|err| request_error(err.to_string()))?)),
        "thread/realtime/appendText" => Ok(Ok(serde_json::to_value(
            ThreadRealtimeAppendTextResponse {},
        )
        .map_err(|err| request_error(err.to_string()))?)),
        "thread/realtime/stop" => Ok(Ok(serde_json::to_value(ThreadRealtimeStopResponse {})
            .map_err(|err| request_error(err.to_string()))?)),
        "thread/requestPermission" => Err(request_error(
            "thread/requestPermission is handled asynchronously by permission callbacks",
        )),
        _ => Err(request_error(format!(
            "goose backend does not yet support `{method}`"
        ))),
    }
}

impl GooseAcpClient {
    pub async fn connect(args: GooseAcpConnectArgs) -> IoResult<Self> {
        let channel_capacity = args.channel_capacity.max(1);
        let stream = timeout(CONNECT_TIMEOUT, UnixStream::connect(&args.socket_path))
            .await
            .map_err(|_| {
                IoError::new(
                    ErrorKind::TimedOut,
                    format!(
                        "timed out connecting to goose backend at `{}`",
                        args.socket_path.display()
                    ),
                )
            })?
            .map_err(|err| {
                IoError::other(format!(
                    "failed to connect to goose backend at `{}`: {err}",
                    args.socket_path.display()
                ))
            })?;

        let (read_stream, write_stream) = stream.into_split();
        let transport = sacp::ByteStreams::new(write_stream.compat_write(), read_stream.compat());
        let (command_tx, mut command_rx) = mpsc::channel::<GooseClientCommand>(channel_capacity);
        let (event_tx, event_rx) = mpsc::channel::<AcpEvent>(channel_capacity);
        let state: Arc<tokio::sync::Mutex<GooseSessionState>> =
            Arc::new(tokio::sync::Mutex::new(GooseSessionState::default()));
        let state_for_builder = state.clone();
        let client_name = args.client_name.clone();
        let _client_version = args.client_version.clone();

        let worker_handle = tokio::spawn(async move {
            let event_tx_for_turns = event_tx.clone();
            let result = Client
                .builder()
                .name(client_name)
                .on_receive_notification(
                    {
                        let event_tx = event_tx.clone();
                        let state = state_for_builder.clone();
                        async move |notification: SessionNotification, _cx| {
                            let state = state.lock().await;
                            if let Some(event) = acp_event_for_session_update(&state, &notification)
                                && let Err(err) = event_tx.send(event).await
                            {
                                warn!("failed to forward goose session notification: {err}");
                            }
                            Ok(())
                        }
                    },
                    sacp::on_receive_notification!(),
                )
                .on_receive_request(
                    {
                        let event_tx = event_tx.clone();
                        let state = state.clone();
                        async move |request: RequestPermissionRequest, responder, _cx| {
                            let request_id = RequestId::String(Uuid::new_v4().to_string());
                            let (response_tx, response_rx) = oneshot::channel();
                            {
                                let mut guard = state.lock().await;
                                guard.pending_permissions.insert(
                                    request_id.to_string(),
                                    PendingPermissionRequest {
                                        request: request.clone(),
                                        response_tx,
                                    },
                                );
                                let thread_id = request.session_id.0.to_string();
                                guard.current_session_id = Some(thread_id.clone());
                                let turn_id = guard
                                    .current_turn_id
                                    .clone()
                                    .unwrap_or_else(|| thread_id.clone());
                                let event =
                                    AcpEvent::PermissionRequest(GooseAcpPermissionRequest {
                                        request_id: request_id.clone(),
                                        thread_id,
                                        turn_id,
                                        item_id: request.tool_call.tool_call_id.0.to_string(),
                                        title: request.tool_call.fields.title.clone(),
                                        raw_input: request.tool_call.fields.raw_input.clone(),
                                    });
                                if let Err(err) = event_tx.send(event).await {
                                    warn!("failed to forward goose permission request: {err}");
                                }
                            }

                            let response = response_rx.await.unwrap_or_else(|_| {
                                acp_permission_response(&request, PermissionDecision::Cancel)
                            });
                            responder.respond(response)
                        }
                    },
                    sacp::on_receive_request!(),
                )
                .connect_with(transport, async move |cx| {
                    let _: InitializeResponse = timeout(
                        INITIALIZE_TIMEOUT,
                        cx.send_request(InitializeRequest::new(ProtocolVersion::LATEST))
                            .block_task(),
                    )
                    .await
                    .map_err(|_| sacp::Error::internal_error())?
                    .map_err(|err| sacp::Error::internal_error().data(err.to_string()))?;

                    while let Some(command) = command_rx.recv().await {
                        match command {
                            GooseClientCommand::Request {
                                request,
                                response_tx,
                            } => {
                                let request_id = request.id().clone();
                                let method = request_method_name(&request);
                                let result = handle_goose_request(
                                    &cx,
                                    &state,
                                    &event_tx_for_turns,
                                    request_id,
                                    method,
                                    *request,
                                )
                                .await;
                                let _ = response_tx.send(result);
                            }
                            GooseClientCommand::Notify {
                                _notification: _,
                                response_tx,
                            } => {
                                let _ = response_tx.send(Ok(()));
                            }
                            GooseClientCommand::ResolveServerRequest {
                                request_id,
                                result,
                                response_tx,
                            } => {
                                let result =
                                    resolve_pending_permission(&state, request_id, result).await;
                                let _ = response_tx.send(result);
                            }
                            GooseClientCommand::ResolvePermissionRequest {
                                request_id,
                                decision,
                                response_tx,
                            } => {
                                let result = resolve_pending_permission_with_decision(
                                    &state, request_id, decision,
                                )
                                .await;
                                let _ = response_tx.send(result);
                            }
                            GooseClientCommand::RejectServerRequest {
                                request_id,
                                error,
                                response_tx,
                            } => {
                                let result =
                                    reject_pending_permission(&state, request_id, error).await;
                                let _ = response_tx.send(result);
                            }
                            GooseClientCommand::Shutdown { response_tx } => {
                                let _ = response_tx.send(Ok(()));
                                break;
                            }
                        }
                    }

                    Ok::<(), sacp::Error>(())
                })
                .await;

            if let Err(err) = result {
                let _ = event_tx
                    .send(AcpEvent::Disconnected {
                        message: format!("goose backend connection failed: {err}"),
                    })
                    .await;
            }
        });

        Ok(Self {
            command_tx,
            event_rx,
            worker_handle,
        })
    }

    pub fn request_handle(&self) -> GooseAcpRequestHandle {
        GooseAcpRequestHandle {
            command_tx: self.command_tx.clone(),
        }
    }

    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::Request {
                request: Box::new(request),
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose ACP worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose ACP request channel is closed"))?
    }

    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        let method = request_method_name(&request);
        let response =
            self.request(request)
                .await
                .map_err(|source| TypedRequestError::Transport {
                    method: method.clone(),
                    source,
                })?;
        let result = response.map_err(|source| TypedRequestError::Server {
            method: method.clone(),
            source,
        })?;
        serde_json::from_value(result)
            .map_err(|source| TypedRequestError::Deserialize { method, source })
    }

    pub async fn notify(&self, notification: ClientNotification) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::Notify {
                _notification: notification,
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose ACP worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose ACP notify channel is closed"))?
    }

    pub async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::ResolveServerRequest {
                request_id,
                result,
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose ACP worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose ACP resolve channel is closed"))?
    }

    pub async fn resolve_permission_request(
        &self,
        request_id: RequestId,
        decision: GooseAcpPermissionDecision,
    ) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::ResolvePermissionRequest {
                request_id,
                decision,
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose ACP worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose ACP resolve channel is closed"))?
    }

    pub async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::RejectServerRequest {
                request_id,
                error,
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose ACP worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose ACP reject channel is closed"))?
    }

    pub async fn next_event(&mut self) -> Option<AcpEvent> {
        self.event_rx.recv().await
    }

    pub async fn shutdown(self) -> IoResult<()> {
        let Self {
            command_tx,
            event_rx,
            worker_handle,
        } = self;
        let mut worker_handle = worker_handle;
        drop(event_rx);
        let (response_tx, response_rx) = oneshot::channel();
        let _ = command_tx
            .send(GooseClientCommand::Shutdown { response_tx })
            .await;
        let _ = timeout(Duration::from_secs(5), response_rx).await;
        if let Err(_elapsed) = timeout(Duration::from_secs(5), &mut worker_handle).await {
            worker_handle.abort();
            let _ = worker_handle.await;
        }
        Ok(())
    }
}

impl GooseAcpRequestHandle {
    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::Request {
                request: Box::new(request),
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose ACP worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose ACP request channel is closed"))?
    }

    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        let method = request_method_name(&request);
        let response =
            self.request(request)
                .await
                .map_err(|source| TypedRequestError::Transport {
                    method: method.clone(),
                    source,
                })?;
        let result = response.map_err(|source| TypedRequestError::Server {
            method: method.clone(),
            source,
        })?;
        serde_json::from_value(result)
            .map_err(|source| TypedRequestError::Deserialize { method, source })
    }
}
