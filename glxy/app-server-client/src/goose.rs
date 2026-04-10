use std::collections::HashMap;
use std::io::Error as IoError;
use std::io::ErrorKind;
use std::io::Result as IoResult;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use crate::AppServerEvent;
use crate::RequestResult;
use crate::TypedRequestError;
use crate::request_method_name;
use galaxy_code_app_server_protocol::ApprovalsReviewer;
use galaxy_code_app_server_protocol::AskForApproval;
use galaxy_code_app_server_protocol::ClientRequest;
use galaxy_code_app_server_protocol::CommandExecutionApprovalDecision;
use galaxy_code_app_server_protocol::CommandExecutionRequestApprovalParams;
use galaxy_code_app_server_protocol::CommandExecutionRequestApprovalResponse;
use galaxy_code_app_server_protocol::CommandExecutionSource;
use galaxy_code_app_server_protocol::CommandExecutionStatus;
use galaxy_code_app_server_protocol::JSONRPCErrorError;
use galaxy_code_app_server_protocol::RequestId;
use galaxy_code_app_server_protocol::Result as JsonRpcResult;
use galaxy_code_app_server_protocol::SandboxMode;
use galaxy_code_app_server_protocol::SandboxPolicy;
use galaxy_code_app_server_protocol::ServerNotification;
use galaxy_code_app_server_protocol::ServerRequest;
use galaxy_code_app_server_protocol::SessionSource;
use galaxy_code_app_server_protocol::SkillsListResponse;
use galaxy_code_app_server_protocol::Thread;
use galaxy_code_app_server_protocol::ThreadBackgroundTerminalsCleanResponse;
use galaxy_code_app_server_protocol::ThreadCompactStartResponse;
use galaxy_code_app_server_protocol::ThreadForkResponse;
use galaxy_code_app_server_protocol::ThreadListResponse;
use galaxy_code_app_server_protocol::ThreadLoadedListResponse;
use galaxy_code_app_server_protocol::ThreadReadResponse;
use galaxy_code_app_server_protocol::ThreadRealtimeAppendAudioResponse;
use galaxy_code_app_server_protocol::ThreadRealtimeAppendTextResponse;
use galaxy_code_app_server_protocol::ThreadRealtimeStartResponse;
use galaxy_code_app_server_protocol::ThreadRealtimeStopResponse;
use galaxy_code_app_server_protocol::ThreadResumeResponse;
use galaxy_code_app_server_protocol::ThreadSetNameResponse;
use galaxy_code_app_server_protocol::ThreadShellCommandResponse;
use galaxy_code_app_server_protocol::ThreadStartResponse;
use galaxy_code_app_server_protocol::ThreadUnsubscribeResponse;
use galaxy_code_app_server_protocol::ThreadUnsubscribeStatus;
use galaxy_code_app_server_protocol::Turn;
use galaxy_code_app_server_protocol::TurnInterruptResponse;
use galaxy_code_app_server_protocol::TurnStartResponse;
use galaxy_code_app_server_protocol::TurnSteerResponse;
use galaxy_code_app_server_protocol::UserInput;
use galaxy_code_protocol::protocol::SandboxPolicy as CoreSandboxPolicy;
use sacp::Client;
use sacp::ConnectionTo;
use sacp::schema::ContentBlock;
use sacp::schema::InitializeRequest;
use sacp::schema::PermissionOptionKind;
use sacp::schema::ProtocolVersion;
use sacp::schema::RequestPermissionOutcome;
use sacp::schema::RequestPermissionRequest;
use sacp::schema::RequestPermissionResponse;
use sacp::schema::SelectedPermissionOutcome;
use sacp::schema::SessionNotification;
use sacp::schema::SessionUpdate;
use serde::de::DeserializeOwned;
use tokio::io::split as tokio_split;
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
pub struct GooseAppServerConnectArgs {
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
        #[allow(dead_code)]
        notification: galaxy_code_app_server_protocol::ClientNotification,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    ResolveServerRequest {
        request_id: RequestId,
        result: JsonRpcResult,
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
pub struct GooseAppServerRequestHandle {
    command_tx: mpsc::Sender<GooseClientCommand>,
}

pub struct GooseAppServerClient {
    command_tx: mpsc::Sender<GooseClientCommand>,
    event_rx: mpsc::Receiver<AppServerEvent>,
    worker_handle: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct GooseSessionState {
    current_session_id: Option<String>,
    current_turn_id: Option<String>,
    current_cwd: Option<PathBuf>,
    pending_permissions: HashMap<String, PendingPermissionRequest>,
    known_threads: HashMap<String, Thread>,
}

struct PendingPermissionRequest {
    request: RequestPermissionRequest,
    response_tx: oneshot::Sender<RequestPermissionResponse>,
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
        status: galaxy_code_app_server_protocol::ThreadStatus::Idle,
        path: None,
        cwd: cwd.into(),
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        source: SessionSource::Cli,
        agent_nickname: None,
        agent_role: None,
        git_info: None,
        name: title,
        turns: Vec::new(),
    }
}

fn turn_from_prompt(prompt: &[UserInput]) -> Turn {
    let mut text = String::new();
    for block in prompt {
        if let UserInput::Text { text: value, .. } = block {
            text.push_str(value);
        }
    }

    Turn {
        id: Uuid::new_v4().to_string(),
        items: if text.is_empty() {
            Vec::new()
        } else {
            vec![galaxy_code_app_server_protocol::ThreadItem::UserMessage {
                id: Uuid::new_v4().to_string(),
                content: vec![UserInput::Text {
                    text,
                    text_elements: Vec::new(),
                }],
            }]
        },
        status: galaxy_code_app_server_protocol::TurnStatus::InProgress,
        error: None,
    }
}

fn sandbox_policy_for_thread(sandbox_mode: Option<SandboxMode>) -> SandboxPolicy {
    let mode = sandbox_mode.unwrap_or(SandboxMode::WorkspaceWrite);
    let core_policy = match mode.to_core() {
        galaxy_code_protocol::config_types::SandboxMode::ReadOnly => {
            CoreSandboxPolicy::new_read_only_policy()
        }
        galaxy_code_protocol::config_types::SandboxMode::WorkspaceWrite => {
            CoreSandboxPolicy::new_workspace_write_policy()
        }
        galaxy_code_protocol::config_types::SandboxMode::DangerFullAccess => {
            CoreSandboxPolicy::DangerFullAccess
        }
    };
    SandboxPolicy::from(core_policy)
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PermissionDecision {
    AllowAlways,
    AllowOnce,
    #[allow(dead_code)]
    RejectAlways,
    RejectOnce,
    Cancel,
}

fn app_server_permission_response(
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
        PermissionDecision::RejectAlways => request
            .options
            .iter()
            .find(|opt| opt.kind == PermissionOptionKind::RejectAlways)
            .or_else(|| {
                request
                    .options
                    .iter()
                    .find(|opt| opt.kind == PermissionOptionKind::RejectOnce)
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

fn app_server_event_for_session_update(
    state: &GooseSessionState,
    notification: &SessionNotification,
) -> Option<AppServerEvent> {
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
                galaxy_code_app_server_protocol::AgentMessageDeltaNotification {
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
                galaxy_code_app_server_protocol::ReasoningTextDeltaNotification {
                    thread_id,
                    turn_id,
                    item_id,
                    delta,
                    content_index: 0,
                },
            ))
        }
        SessionUpdate::Plan(plan) => Some(ServerNotification::PlanDelta(
            galaxy_code_app_server_protocol::PlanDeltaNotification {
                thread_id,
                turn_id,
                item_id,
                delta: format!("{plan:?}"),
            },
        )),
        SessionUpdate::ToolCall(tool_call) => Some(ServerNotification::ItemStarted(
            galaxy_code_app_server_protocol::ItemStartedNotification {
                thread_id,
                turn_id,
                item: galaxy_code_app_server_protocol::ThreadItem::CommandExecution {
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
                galaxy_code_app_server_protocol::CommandExecutionOutputDeltaNotification {
                    thread_id,
                    turn_id,
                    item_id,
                    delta,
                },
            ))
        }
        SessionUpdate::CurrentModeUpdate(update) => Some(ServerNotification::ThreadStatusChanged(
            galaxy_code_app_server_protocol::ThreadStatusChangedNotification {
                thread_id,
                status: galaxy_code_app_server_protocol::ThreadStatus::Active {
                    active_flags: if update.current_mode_id.0.as_ref().is_empty() {
                        Vec::new()
                    } else {
                        vec![galaxy_code_app_server_protocol::ThreadActiveFlag::WaitingOnApproval]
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

    Some(AppServerEvent::ServerNotification(event))
}

impl GooseAppServerClient {
    pub async fn connect(args: GooseAppServerConnectArgs) -> IoResult<Self> {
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

        let (read_stream, write_stream) = tokio_split(stream);
        let transport = sacp::ByteStreams::new(write_stream.compat_write(), read_stream.compat());
        let (command_tx, mut command_rx) = mpsc::channel::<GooseClientCommand>(channel_capacity);
        let (event_tx, event_rx) = mpsc::channel::<AppServerEvent>(channel_capacity);
        let pending_permissions: Arc<tokio::sync::Mutex<GooseSessionState>> =
            Arc::new(tokio::sync::Mutex::new(GooseSessionState::default()));
        let pending_permissions_clone = pending_permissions.clone();
        let client_name = args.client_name.clone();
        let _client_version = args.client_version;
        let worker_handle = tokio::spawn(async move {
            let result = Client
                .builder()
                .name(client_name)
                .on_receive_notification(
                    {
                        let event_tx = event_tx.clone();
                        let state = pending_permissions_clone.clone();
                        async move |notification: SessionNotification, _cx| {
                            let state = state.lock().await;
                            if let Some(event) =
                                app_server_event_for_session_update(&state, &notification)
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
                        let state = pending_permissions.clone();
                        async move |request: RequestPermissionRequest, responder, _cx| {
                            let request_id = RequestId::String(Uuid::new_v4().to_string());
                            let (response_tx, response_rx) = oneshot::channel();
                            {
                                let mut guard = state.lock().await;
                                guard.pending_permissions.insert(
                                    request_id.clone().to_string(),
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
                                let command = request
                                    .tool_call
                                    .fields
                                    .raw_input
                                    .as_ref()
                                    .map(ToString::to_string)
                                    .or_else(|| request.tool_call.fields.title.clone())
                                    .unwrap_or_else(|| "permission request".to_string());
                                let params = CommandExecutionRequestApprovalParams {
                                    thread_id,
                                    turn_id,
                                    item_id: request.tool_call.tool_call_id.0.to_string(),
                                    approval_id: Some(request.tool_call.tool_call_id.0.to_string()),
                                    reason: request.tool_call.fields.title.clone(),
                                    network_approval_context: None,
                                    command: Some(command),
                                    cwd: None,
                                    command_actions: None,
                                    additional_permissions: None,
                                    proposed_execpolicy_amendment: None,
                                    proposed_network_policy_amendments: None,
                                    available_decisions: Some(vec![
                                        CommandExecutionApprovalDecision::Accept,
                                        CommandExecutionApprovalDecision::AcceptForSession,
                                        CommandExecutionApprovalDecision::Decline,
                                        CommandExecutionApprovalDecision::Cancel,
                                    ]),
                                };
                                let event = AppServerEvent::ServerRequest(
                                    ServerRequest::CommandExecutionRequestApproval {
                                        request_id: request_id.clone(),
                                        params,
                                    },
                                );
                                if let Err(err) = event_tx.send(event).await {
                                    warn!("failed to forward goose permission request: {err}");
                                }
                            }

                            let response = response_rx.await.unwrap_or_else(|_| {
                                app_server_permission_response(&request, PermissionDecision::Cancel)
                            });
                            responder.respond(response)
                        }
                    },
                    sacp::on_receive_request!(),
                )
                .connect_with(transport, async move |cx: ConnectionTo<sacp::Agent>| {
                    let _init = timeout(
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
                                    &pending_permissions,
                                    request_id,
                                    method,
                                    *request,
                                )
                                .await;
                                let _ = response_tx.send(result);
                            }
                            GooseClientCommand::Notify {
                                notification: _,
                                response_tx,
                            } => {
                                // Galaxy Code client notifications are a JSON-RPC app-server concept;
                                // the Goose ACP transport does not carry these after initialize.
                                let _ = response_tx.send(Ok(()));
                            }
                            GooseClientCommand::ResolveServerRequest {
                                request_id,
                                result,
                                response_tx,
                            } => {
                                let result = resolve_pending_permission(
                                    &pending_permissions,
                                    request_id,
                                    result,
                                )
                                .await;
                                let _ = response_tx.send(result);
                            }
                            GooseClientCommand::RejectServerRequest {
                                request_id,
                                error,
                                response_tx,
                            } => {
                                let result = reject_pending_permission(
                                    &pending_permissions,
                                    request_id,
                                    error,
                                )
                                .await;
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
                    .send(AppServerEvent::Disconnected {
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

    pub fn request_handle(&self) -> GooseAppServerRequestHandle {
        GooseAppServerRequestHandle {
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
            .map_err(|_| request_error("goose app-server worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose app-server request channel is closed"))?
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

    pub async fn notify(
        &self,
        notification: galaxy_code_app_server_protocol::ClientNotification,
    ) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::Notify {
                notification,
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose app-server worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose app-server notify channel is closed"))?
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
            .map_err(|_| request_error("goose app-server worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose app-server resolve channel is closed"))?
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
            .map_err(|_| request_error("goose app-server worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose app-server reject channel is closed"))?
    }

    pub async fn next_event(&mut self) -> Option<AppServerEvent> {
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

impl GooseAppServerRequestHandle {
    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(GooseClientCommand::Request {
                request: Box::new(request),
                response_tx,
            })
            .await
            .map_err(|_| request_error("goose app-server worker channel is closed"))?;
        response_rx
            .await
            .map_err(|_| request_error("goose app-server request channel is closed"))?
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
    let response = app_server_permission_response(&pending.request, decision);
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
    let response = app_server_permission_response(&pending.request, PermissionDecision::Cancel);
    pending
        .response_tx
        .send(response)
        .map_err(|_| request_error("goose permission responder dropped"))?;
    Ok(())
}

async fn handle_goose_request(
    cx: &ConnectionTo<sacp::Agent>,
    state: &Arc<tokio::sync::Mutex<GooseSessionState>>,
    _request_id: RequestId,
    method: String,
    request: ClientRequest,
) -> IoResult<RequestResult> {
    match method.as_str() {
        "thread/start" => {
            let ClientRequest::ThreadStart { params, .. } = request else {
                return Err(request_error("thread/start request shape mismatch"));
            };
            let cwd = params
                .cwd
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let response: galaxy_code_app_server_protocol::ThreadStartResponse = {
                let new_session = cx
                    .send_request(sacp::schema::NewSessionRequest::new(cwd.clone()))
                    .block_task()
                    .await
                    .map_err(|err| request_error(err.to_string()))?;
                let thread = thread_from_session(
                    new_session.session_id.0.to_string(),
                    cwd.clone(),
                    None,
                    "goose",
                );
                {
                    let mut guard = state.lock().await;
                    guard.current_session_id = Some(thread.id.clone());
                    guard.current_cwd = Some(cwd.clone());
                    guard
                        .known_threads
                        .insert(thread.id.clone(), thread.clone());
                }
                ThreadStartResponse {
                    thread,
                    model: params.model.unwrap_or_else(|| "goose".to_string()),
                    model_provider: "goose".to_string(),
                    service_tier: params.service_tier.flatten(),
                    cwd,
                    approval_policy: params
                        .approval_policy
                        .unwrap_or(AskForApproval::UnlessTrusted),
                    approvals_reviewer: params
                        .approvals_reviewer
                        .unwrap_or(ApprovalsReviewer::User),
                    sandbox: sandbox_policy_for_thread(params.sandbox),
                    reasoning_effort: None,
                }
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
            let response: ThreadResumeResponse = {
                let thread = thread_from_session(
                    params.thread_id.clone(),
                    cwd.clone(),
                    None,
                    params
                        .model_provider
                        .clone()
                        .unwrap_or_else(|| "goose".to_string()),
                );
                {
                    let mut guard = state.lock().await;
                    guard.current_session_id = Some(thread.id.clone());
                    guard.current_cwd = Some(cwd.clone());
                    guard
                        .known_threads
                        .insert(thread.id.clone(), thread.clone());
                }
                ThreadResumeResponse {
                    thread,
                    model: params.model.unwrap_or_else(|| "goose".to_string()),
                    model_provider: params.model_provider.unwrap_or_else(|| "goose".to_string()),
                    service_tier: params.service_tier.flatten(),
                    cwd,
                    approval_policy: params
                        .approval_policy
                        .unwrap_or(AskForApproval::UnlessTrusted),
                    approvals_reviewer: params
                        .approvals_reviewer
                        .unwrap_or(ApprovalsReviewer::User),
                    sandbox: sandbox_policy_for_thread(params.sandbox),
                    reasoning_effort: None,
                }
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
            let response: ThreadForkResponse = {
                let thread = thread_from_session(
                    Uuid::new_v4().to_string(),
                    cwd.clone(),
                    None,
                    params
                        .model_provider
                        .clone()
                        .unwrap_or_else(|| "goose".to_string()),
                );
                ThreadForkResponse {
                    thread,
                    model: params.model.unwrap_or_else(|| "goose".to_string()),
                    model_provider: params.model_provider.unwrap_or_else(|| "goose".to_string()),
                    service_tier: params.service_tier.flatten(),
                    cwd,
                    approval_policy: params
                        .approval_policy
                        .unwrap_or(AskForApproval::UnlessTrusted),
                    approvals_reviewer: params
                        .approvals_reviewer
                        .unwrap_or(ApprovalsReviewer::User),
                    sandbox: sandbox_policy_for_thread(params.sandbox),
                    reasoning_effort: None,
                }
            };
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/list" => {
            let response = ThreadListResponse {
                data: state.lock().await.known_threads.values().cloned().collect(),
                next_cursor: None,
            };
            Ok(Ok(
                serde_json::to_value(response).map_err(|err| request_error(err.to_string()))?
            ))
        }
        "thread/loaded/list" => {
            let response = ThreadLoadedListResponse {
                data: state.lock().await.known_threads.keys().cloned().collect(),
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
                .unwrap_or_else(|| {
                    thread_from_session(params.thread_id.clone(), ".", None, "goose")
                });
            Ok(Ok(serde_json::to_value(ThreadReadResponse { thread })
                .map_err(|err| request_error(err.to_string()))?))
        }
        "turn/start" => {
            let ClientRequest::TurnStart { params, .. } = request else {
                return Err(request_error("turn/start request shape mismatch"));
            };
            let turn = turn_from_prompt(&params.input);
            {
                let mut guard = state.lock().await;
                guard.current_session_id = Some(params.thread_id.clone());
                guard.current_turn_id = Some(turn.id.clone());
                if let Some(cwd) = params.cwd.clone() {
                    guard.current_cwd = Some(cwd);
                }
            }
            // Forward the prompt to Goose so its backend does the actual work.
            let prompt_blocks: Vec<ContentBlock> = params
                .input
                .into_iter()
                .map(|input| match input {
                    UserInput::Text { text, .. } => {
                        ContentBlock::Text(sacp::schema::TextContent::new(text))
                    }
                    UserInput::Image { url } => {
                        ContentBlock::Text(sacp::schema::TextContent::new(url))
                    }
                    UserInput::LocalImage { path } => ContentBlock::Text(
                        sacp::schema::TextContent::new(path.to_string_lossy().to_string()),
                    ),
                    UserInput::Skill { name, path } => ContentBlock::Text(
                        sacp::schema::TextContent::new(format!("{name} ({})", path.display())),
                    ),
                    UserInput::Mention { name, path } => ContentBlock::Text(
                        sacp::schema::TextContent::new(format!("{name} ({path})")),
                    ),
                })
                .collect();
            let session_id = params.thread_id.clone();
            let prompt_request = sacp::schema::PromptRequest::new(session_id, prompt_blocks);
            let _ = cx.send_request(prompt_request).block_task().await;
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
            status: ThreadUnsubscribeStatus::Unsubscribed,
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
        _ => Err(request_error(format!(
            "goose backend does not yet support `{method}`"
        ))),
    }
}
