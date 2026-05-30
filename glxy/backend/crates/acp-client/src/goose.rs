use std::collections::HashMap;
use std::future::Future;
use std::io::Error as IoError;
use std::io::ErrorKind;
use std::io::Result as IoResult;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::AcpEvent;
use crate::SacpRequestError;
use galaxy_code_acp_protocol::CommandExecutionApprovalDecision;
use galaxy_code_acp_protocol::CommandExecutionRequestApprovalResponse;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_acp_protocol::RequestId;
use galaxy_code_acp_protocol::Result as JsonRpcResult;
use sacp::Client;
use sacp::ConnectionTo;
use sacp::schema::InitializeRequest;
use sacp::schema::InitializeResponse;
use sacp::schema::PermissionOptionKind;
use sacp::schema::ProtocolVersion;
use sacp::schema::RequestPermissionOutcome;
use sacp::schema::RequestPermissionRequest;
use sacp::schema::RequestPermissionResponse;
use sacp::schema::SelectedPermissionOutcome;
use sacp::schema::SessionNotification;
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

/// Type-erased SACP request: a closure that captures the typed request and
/// sends it over the `ConnectionTo<Agent>`, returning a JSON value.
type BoxedSacpRequest = Box<
    dyn FnOnce(
            ConnectionTo<sacp::Agent>,
        )
            -> Pin<Box<dyn Future<Output = Result<serde_json::Value, sacp::Error>> + Send>>
        + Send,
>;

/// Type-erased SACP notification: a closure that captures the typed notification
/// and sends it over the `ConnectionTo<Agent>`.
type BoxedSacpNotification =
    Box<dyn FnOnce(ConnectionTo<sacp::Agent>) -> Result<(), sacp::Error> + Send>;

enum GooseClientCommand {
    SacpRequest {
        request: BoxedSacpRequest,
        response_tx: oneshot::Sender<Result<serde_json::Value, sacp::Error>>,
    },
    SacpNotification {
        notification: BoxedSacpNotification,
        response_tx: oneshot::Sender<Result<(), sacp::Error>>,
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
    event_tx: mpsc::Sender<AcpEvent>,
}

pub struct GooseAcpClient {
    command_tx: mpsc::Sender<GooseClientCommand>,
    event_tx: mpsc::Sender<AcpEvent>,
    event_rx: mpsc::Receiver<AcpEvent>,
    worker_handle: tokio::task::JoinHandle<()>,
}

struct PendingPermissionRequest {
    request: RequestPermissionRequest,
    response_tx: oneshot::Sender<RequestPermissionResponse>,
}

/// Pending permission requests, keyed by request ID string.
///
/// This is the only mutable state the worker needs — permission requests
/// arrive as SACP `RequestPermissionRequest` and must be held until the
/// TUI resolves them.
type PendingPermissions = Arc<tokio::sync::Mutex<HashMap<String, PendingPermissionRequest>>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PermissionDecision {
    AllowAlways,
    AllowOnce,
    RejectOnce,
    Cancel,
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

async fn resolve_pending_permission(
    pending_permissions: &PendingPermissions,
    request_id: RequestId,
    result: JsonRpcResult,
) -> IoResult<()> {
    let mut guard = pending_permissions.lock().await;
    let Some(pending) = guard.remove(&request_id.to_string()) else {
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
    pending_permissions: &PendingPermissions,
    request_id: RequestId,
    decision: GooseAcpPermissionDecision,
) -> IoResult<()> {
    let mut guard = pending_permissions.lock().await;
    let Some(pending) = guard.remove(&request_id.to_string()) else {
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
    pending_permissions: &PendingPermissions,
    request_id: RequestId,
    error: JSONRPCErrorError,
) -> IoResult<()> {
    let mut guard = pending_permissions.lock().await;
    let Some(pending) = guard.remove(&request_id.to_string()) else {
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

impl GooseAcpClient {
    pub async fn connect(args: GooseAcpConnectArgs) -> IoResult<Self> {
        let channel_capacity = args.channel_capacity.max(1);
        let stream = timeout(CONNECT_TIMEOUT, UnixStream::connect(&args.socket_path))
            .await
            .map_err(|_| {
                IoError::new(
                    ErrorKind::TimedOut,
                    format!(
                        "timed out connecting to glxy backend at `{}`",
                        args.socket_path.display()
                    ),
                )
            })?
            .map_err(|err| {
                IoError::other(format!(
                    "failed to connect to glxy backend at `{}`: {err}",
                    args.socket_path.display()
                ))
            })?;

        let (read_stream, write_stream) = stream.into_split();
        let transport = sacp::ByteStreams::new(write_stream.compat_write(), read_stream.compat());
        let (command_tx, mut command_rx) = mpsc::channel::<GooseClientCommand>(channel_capacity);
        let (event_tx, event_rx) = mpsc::channel::<AcpEvent>(channel_capacity);
        let pending_permissions: PendingPermissions =
            Arc::new(tokio::sync::Mutex::new(HashMap::new()));
        let client_name = args.client_name.clone();
        let event_tx_for_client = event_tx.clone();

        let worker_handle = tokio::spawn(async move {
            let result = Client
                .builder()
                .name(client_name)
                .on_receive_notification(
                    {
                        let event_tx = event_tx.clone();
                        // Forward SACP SessionNotification directly — no
                        // translation layer.
                        async move |notification: SessionNotification, _cx| {
                            if let Err(err) = event_tx
                                .send(AcpEvent::SessionNotification(notification))
                                .await
                            {
                                warn!("failed to forward session notification: {err}");
                            }
                            Ok(())
                        }
                    },
                    sacp::on_receive_notification!(),
                )
                .on_receive_request(
                    {
                        let event_tx = event_tx.clone();
                        let pending_permissions = pending_permissions.clone();
                        async move |request: RequestPermissionRequest, responder, _cx| {
                            let request_id = RequestId::String(Uuid::new_v4().to_string());
                            let (response_tx, response_rx) = oneshot::channel();
                            {
                                let mut guard = pending_permissions.lock().await;
                                guard.insert(
                                    request_id.to_string(),
                                    PendingPermissionRequest {
                                        request: request.clone(),
                                        response_tx,
                                    },
                                );
                                let thread_id = request.session_id.0.to_string();
                                let event =
                                    AcpEvent::PermissionRequest(GooseAcpPermissionRequest {
                                        request_id: request_id.clone(),
                                        thread_id: thread_id.clone(),
                                        turn_id: thread_id,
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
                            GooseClientCommand::SacpRequest {
                                request,
                                response_tx,
                            } => {
                                // Spawn the request as a task so the worker
                                // loop stays free to process other commands
                                // (cancel, permissions, etc.) while a
                                // long-running request like PromptRequest is
                                // in flight.
                                let cx_clone = cx.clone();
                                let _ = cx.spawn(async move {
                                    let result = request(cx_clone).await;
                                    let _ = response_tx.send(result);
                                    Ok::<(), sacp::Error>(())
                                });
                            }
                            GooseClientCommand::SacpNotification {
                                notification,
                                response_tx,
                            } => {
                                let result = notification(cx.clone());
                                let _ = response_tx.send(result);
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
                            GooseClientCommand::ResolvePermissionRequest {
                                request_id,
                                decision,
                                response_tx,
                            } => {
                                let result = resolve_pending_permission_with_decision(
                                    &pending_permissions,
                                    request_id,
                                    decision,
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
                    .send(AcpEvent::Disconnected {
                        message: format!("glxy backend connection failed: {err}"),
                    })
                    .await;
            }
        });

        Ok(Self {
            command_tx,
            event_tx: event_tx_for_client,
            event_rx,
            worker_handle,
        })
    }

    pub fn request_handle(&self) -> GooseAcpRequestHandle {
        GooseAcpRequestHandle {
            command_tx: self.command_tx.clone(),
            event_tx: self.event_tx.clone(),
        }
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
            ..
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
    /// Send a typed SACP request directly to the backend.
    ///
    /// The request is serialized, forwarded to the worker task which holds
    /// the `ConnectionTo<Agent>`, and the typed response is returned.
    pub async fn send_sacp_request<R>(&self, request: R) -> Result<R::Response, SacpRequestError>
    where
        R: sacp::JsonRpcRequest + Send + 'static,
        R::Response: serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
    {
        let (response_tx, response_rx) = oneshot::channel();

        // Type-erase the request into a closure that captures both the typed
        // request and the ConnectionTo handle.
        let boxed: BoxedSacpRequest = Box::new(move |cx: ConnectionTo<sacp::Agent>| {
            Box::pin(async move {
                let response = cx.send_request(request).block_task().await?;
                serde_json::to_value(&response)
                    .map_err(|err| sacp::Error::internal_error().data(err.to_string()))
            })
        });

        self.command_tx
            .send(GooseClientCommand::SacpRequest {
                request: boxed,
                response_tx,
            })
            .await
            .map_err(|_| SacpRequestError::ChannelClosed)?;

        let json_value = response_rx
            .await
            .map_err(|_| SacpRequestError::ChannelClosed)?
            .map_err(SacpRequestError::Sacp)?;

        serde_json::from_value(json_value).map_err(|err| {
            SacpRequestError::Sacp(sacp::Error::internal_error().data(err.to_string()))
        })
    }

    /// Send a raw JSON-RPC request by method name, bypassing typed request structs.
    ///
    /// Useful when the caller is in a crate that cannot take a compile-time
    /// dependency on the `sacp` git crate (e.g. the TUI crate, which uses
    /// the workspace path alias for sacp while goose-sdk uses the git dep).
    pub async fn send_raw_request(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, SacpRequestError> {
        let untyped = sacp::UntypedMessage::new(method, params).map_err(|e| {
            SacpRequestError::Sacp(sacp::Error::internal_error().data(e.to_string()))
        })?;
        self.send_sacp_request(untyped).await
    }

    /// Send a fire-and-forget SACP notification to the backend.
    pub async fn send_sacp_notification<N>(&self, notification: N) -> Result<(), SacpRequestError>
    where
        N: sacp::JsonRpcNotification + Send + 'static,
    {
        let (response_tx, response_rx) = oneshot::channel();

        let boxed: BoxedSacpNotification =
            Box::new(move |cx: ConnectionTo<sacp::Agent>| cx.send_notification(notification));

        self.command_tx
            .send(GooseClientCommand::SacpNotification {
                notification: boxed,
                response_tx,
            })
            .await
            .map_err(|_| SacpRequestError::ChannelClosed)?;

        response_rx
            .await
            .map_err(|_| SacpRequestError::ChannelClosed)?
            .map_err(SacpRequestError::Sacp)
    }

    /// Access the event sender for injecting synthetic events.
    pub fn event_tx(&self) -> &mpsc::Sender<AcpEvent> {
        &self.event_tx
    }
}
