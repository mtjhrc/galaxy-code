use std::collections::HashMap;
use std::io::Error as IoError;
use std::io::ErrorKind;
use std::io::Result as IoResult;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::AcpEvent;
use agent_client_protocol::Agent;
use agent_client_protocol::ByteStreams;
use agent_client_protocol::Client;
use agent_client_protocol::Error;
use agent_client_protocol::ErrorCode;
use agent_client_protocol::JsonRpcRequest;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::Responder;
use agent_client_protocol::v1::schema::AGENT_METHOD_NAMES;
use agent_client_protocol::v1::schema::AgentCapabilities;
use agent_client_protocol::v1::schema::CancelNotification;
use agent_client_protocol::v1::schema::ClientCapabilities;
use agent_client_protocol::v1::schema::Implementation;
use agent_client_protocol::v1::schema::InitializeRequest;
use agent_client_protocol::v1::schema::PermissionOptionKind;
use agent_client_protocol::v1::schema::RequestPermissionOutcome;
use agent_client_protocol::v1::schema::RequestPermissionRequest;
use agent_client_protocol::v1::schema::RequestPermissionResponse;
use agent_client_protocol::v1::schema::SelectedPermissionOutcome;
use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::v1::schema::SessionNotification;
use agent_client_protocol::v1::schema::SubagentCapabilities;
use galaxy_code_acp_protocol::CommandExecutionApprovalDecision;
use galaxy_code_acp_protocol::CommandExecutionRequestApprovalResponse;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_acp_protocol::RequestId;
use galaxy_code_acp_protocol::Result as JsonRpcResult;
use tokio::net::UnixStream;
use tokio::sync::Mutex;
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
pub struct AcpPermissionRequest {
    pub request_id: RequestId,
    pub thread_id: String,
    pub item_id: String,
    pub title: Option<String>,
    pub options: Vec<agent_client_protocol::v1::schema::PermissionOption>,
    pub raw_input: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub enum AcpPermissionDecision {
    Select(agent_client_protocol::v1::schema::PermissionOptionId),
    AllowOnce,
    RejectOnce,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct AcpConnectArgs {
    pub socket_path: PathBuf,
    pub client_name: String,
    pub client_version: String,
    pub channel_capacity: usize,
}

use glxy_sdk::custom_requests::ExecutorConnectResponse;
use glxy_sdk::custom_requests::ExecutorStart;
use glxy_sdk::custom_requests::ExecutorStartRequest;
use glxy_sdk::custom_requests::SshPromptRequest;
use glxy_sdk::custom_requests::SshPromptResponse;
type PromptSender = mpsc::Sender<(String, oneshot::Sender<String>)>;
type Prompts = Arc<std::sync::Mutex<Option<(String, String, PromptSender)>>>;
struct PromptGuard(Prompts);
impl Drop for PromptGuard {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

#[derive(Clone)]
pub struct AcpRequestHandle {
    prompts: Prompts,
    connection: ConnectionTo<Agent>,
    capabilities: Arc<AgentCapabilities>,
    event_tx: mpsc::Sender<AcpEvent>,
}

pub struct AcpClient {
    handle: AcpRequestHandle,
    pending_permissions: PendingPermissions,
    event_rx: mpsc::Receiver<AcpEvent>,
    shutdown_tx: oneshot::Sender<()>,
    worker_handle: tokio::task::JoinHandle<()>,
}

struct PendingPermissionRequest {
    request: RequestPermissionRequest,
    responder: Responder<RequestPermissionResponse>,
}

type PendingPermissions = Arc<Mutex<HashMap<String, PendingPermissionRequest>>>;

fn acp_permission_response(
    request: &RequestPermissionRequest,
    decision: AcpPermissionDecision,
) -> RequestPermissionResponse {
    // A one-time decision must never be promoted to a persistent one.
    let selected = request.options.iter().find(|option| match &decision {
        AcpPermissionDecision::Select(id) => option.option_id == *id,
        AcpPermissionDecision::AllowOnce => option.kind == PermissionOptionKind::AllowOnce,
        AcpPermissionDecision::RejectOnce => option.kind == PermissionOptionKind::RejectOnce,
        AcpPermissionDecision::Cancel => false,
    });
    let outcome = match selected {
        Some(option) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
            option.option_id.clone(),
        )),
        None => RequestPermissionOutcome::Cancelled,
    };
    RequestPermissionResponse::new(outcome)
}

impl AcpClient {
    /// Connect and complete version negotiation before making the connection available.
    pub async fn connect(args: AcpConnectArgs) -> IoResult<Self> {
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

        let (read, write) = stream.into_split();
        let transport = ByteStreams::new(write.compat_write(), read.compat());
        let (event_tx, event_rx) = mpsc::channel(args.channel_capacity.max(1));
        let pending_permissions = PendingPermissions::default();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();

        let prompts: Prompts = Default::default();
        let client = Client
            .v1()
            .name(args.client_name.clone())
            .on_receive_notification(
                {
                    let event_tx = event_tx.clone();
                    async move |notification: SessionNotification, _cx| {
                        event_tx
                            .send(AcpEvent::SessionNotification(Box::new(notification)))
                            .await
                            .map_err(Error::into_internal_error)
                    }
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                {
                    let prompts = prompts.clone();
                    async move |request: SshPromptRequest, responder, cx| {
                        let target = match prompts.lock() {
                            Ok(guard) => guard
                                .as_ref()
                                .filter(|(session, dest, _)| {
                                    session == &request.session_id && dest == &request.destination
                                })
                                .map(|(_, _, tx)| tx.clone()),
                            Err(_) => {
                                return responder.respond_with_error(
                                    Error::internal_error().data("SSH prompt lock poisoned"),
                                );
                            }
                        };
                        let Some(tx) = target else {
                            return responder.respond_with_error(
                                Error::invalid_request().data("no matching SSH operation"),
                            );
                        };
                        cx.spawn(async move {
                            let (answer, rx) = oneshot::channel();
                            if tx.send((request.prompt, answer)).await.is_ok()
                                && let Ok(answer) = rx.await
                            {
                                return responder.respond(SshPromptResponse { answer });
                            }
                            responder.respond_with_error(
                                Error::invalid_request().data("SSH prompt cancelled"),
                            )
                        })
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                {
                    let event_tx = event_tx.clone();
                    let pending = pending_permissions.clone();
                    async move |request: RequestPermissionRequest, responder, _cx| {
                        let id = Uuid::new_v4().to_string();
                        let event = AcpEvent::PermissionRequest(AcpPermissionRequest {
                            request_id: RequestId::String(id.clone()),
                            thread_id: request.session_id.to_string(),
                            item_id: request.tool_call.tool_call_id.to_string(),
                            title: request.tool_call.fields.title.clone(),
                            options: request.options.clone(),
                            raw_input: request.tool_call.fields.raw_input.clone(),
                        });
                        // Keep the typed responder so other messages (including
                        // cancellation) can be processed while the user decides.
                        pending
                            .lock()
                            .await
                            .insert(id, PendingPermissionRequest { request, responder });
                        event_tx
                            .send(event)
                            .await
                            .map_err(Error::into_internal_error)
                    }
                },
                agent_client_protocol::on_receive_request!(),
            );

        let worker_tx = event_tx.clone();

        let worker_handle = tokio::spawn(async move {
            let result = client
                .connect_with(transport, async move |cx| {
                    if ready_tx.send(cx.clone()).is_err() {
                        return Ok(());
                    }
                    tokio::select! {
                        _ = shutdown_rx => Ok(()),
                        () = cx.incoming_closed() => Err(Error::new(ErrorCode::INTERNAL_ERROR, "glxy backend closed the connection")),
                    }
                })
                .await;

            if let Err(err) = result {
                let _ = worker_tx
                    .send(AcpEvent::Disconnected {
                        message: format!("glxy backend connection failed: {err}"),
                    })
                    .await;
            }
        });

        let connection = ready_rx.await.map_err(IoError::other)?;
        let initialize = InitializeRequest::new(ProtocolVersion::V1)
            .client_capabilities(ClientCapabilities::new().subagents(SubagentCapabilities::new()))
            .client_info(Implementation::new(args.client_name, args.client_version));
        let response = timeout(
            INITIALIZE_TIMEOUT,
            connection.send_request(initialize).block_task(),
        )
        .await
        .map_err(|_| IoError::new(ErrorKind::TimedOut, "ACP initialization timed out"))?
        .map_err(IoError::other)?;
        if response.protocol_version != ProtocolVersion::V1 {
            return Err(IoError::new(
                ErrorKind::InvalidData,
                format!(
                    "unsupported ACP protocol version {}",
                    response.protocol_version
                ),
            ));
        }

        Ok(Self {
            handle: AcpRequestHandle {
                prompts,
                connection,
                capabilities: Arc::new(response.agent_capabilities),
                event_tx,
            },
            pending_permissions,
            event_rx,
            shutdown_tx,
            worker_handle,
        })
    }

    pub fn request_handle(&self) -> AcpRequestHandle {
        self.handle.clone()
    }

    pub async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> IoResult<()> {
        let response: CommandExecutionRequestApprovalResponse = serde_json::from_value(result)?;
        let decision = match response.decision {
            CommandExecutionApprovalDecision::Accept
            | CommandExecutionApprovalDecision::AcceptForSession
            | CommandExecutionApprovalDecision::AcceptWithExecpolicyAmendment { .. }
            | CommandExecutionApprovalDecision::ApplyNetworkPolicyAmendment { .. } => {
                AcpPermissionDecision::AllowOnce
            }
            CommandExecutionApprovalDecision::Decline => AcpPermissionDecision::RejectOnce,
            CommandExecutionApprovalDecision::Cancel => AcpPermissionDecision::Cancel,
        };
        self.resolve_permission_request(request_id, decision).await
    }

    pub async fn resolve_permission_request(
        &self,
        request_id: RequestId,
        decision: AcpPermissionDecision,
    ) -> IoResult<()> {
        let pending = self
            .pending_permissions
            .lock()
            .await
            .remove(&request_id.to_string())
            .ok_or_else(|| {
                IoError::new(
                    ErrorKind::InvalidInput,
                    format!("unknown glxy permission request `{request_id}`"),
                )
            })?;
        pending
            .responder
            .respond(acp_permission_response(&pending.request, decision))
            .map_err(IoError::other)
    }

    pub async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> IoResult<()> {
        warn!(code = error.code, message = %error.message, "rejecting glxy permission request");
        self.resolve_permission_request(request_id, AcpPermissionDecision::Cancel)
            .await
    }

    /// Cancel the prompt and answer every pending permission request for that session.
    pub async fn cancel_session(&self, session_id: SessionId) -> Result<(), Error> {
        let mut pending = self.pending_permissions.lock().await;
        self.handle
            .connection
            .send_notification(CancelNotification::new(session_id.clone()))?;
        for (_, permission) in pending.extract_if(|_, p| p.request.session_id == session_id) {
            permission
                .responder
                .respond(RequestPermissionResponse::new(
                    RequestPermissionOutcome::Cancelled,
                ))?;
        }
        Ok(())
    }

    pub async fn next_event(&mut self) -> Option<AcpEvent> {
        self.event_rx.recv().await
    }

    pub async fn shutdown(self) -> IoResult<()> {
        drop(self.event_rx);
        let _ = self.shutdown_tx.send(());
        let mut worker = self.worker_handle;
        match timeout(Duration::from_secs(5), &mut worker).await {
            Ok(result) => result.map_err(IoError::other),
            Err(_) => {
                worker.abort();
                Err(IoError::new(
                    ErrorKind::TimedOut,
                    "ACP worker shutdown timed out",
                ))
            }
        }
    }
}

impl AcpRequestHandle {
    /// Accept reverse prompts only for this interactive attachment. Dropping
    /// the request unregisters its callback even during cancellation.
    pub async fn start_ssh(
        &self,
        request: ExecutorStartRequest,
        mut prompt: impl FnMut(String) -> IoResult<String>,
    ) -> Result<ExecutorConnectResponse, Error> {
        let ExecutorStart::Ssh(dest) = &request.target else {
            return Err(Error::invalid_params());
        };
        let (tx, mut rx) = mpsc::channel(1);
        {
            let mut active = self
                .prompts
                .lock()
                .map_err(|_| Error::internal_error().data("SSH prompt lock poisoned"))?;
            if active.is_some() {
                return Err(Error::invalid_request().data("SSH operation already in progress"));
            }
            *active = Some((request.session_id.clone(), dest.clone(), tx));
        }
        let _guard = PromptGuard(self.prompts.clone());
        let start = self.send_request(request);
        tokio::pin!(start);
        loop {
            tokio::select! {
                result=&mut start=>return result,
                Some((text,reply))=rx.recv()=>{
                    let answer=prompt(text).map_err(Error::into_internal_error)?;
                    reply.send(answer).map_err(|_|Error::invalid_request().data("SSH operation cancelled"))?;
                }
            }
        }
    }

    pub async fn send_request<R: JsonRpcRequest>(&self, request: R) -> Result<R::Response, Error> {
        let method = request.method();
        if (method == AGENT_METHOD_NAMES.session_list
            && self.capabilities.session_capabilities.list.is_none())
            || (method == AGENT_METHOD_NAMES.session_load && !self.capabilities.load_session)
        {
            return Err(Error::new(
                ErrorCode::METHOD_NOT_FOUND,
                format!("agent did not advertise {method}"),
            ));
        }
        self.connection.send_request(request).block_task().await
    }

    pub fn supports_prompt_images(&self) -> bool {
        self.capabilities.prompt_capabilities.image
    }

    pub fn supports_agent_messages(&self) -> bool {
        self.capabilities
            .meta
            .as_ref()
            .and_then(|m| m.get("glxy/agentMessage"))
            .and_then(serde_json::Value::as_u64)
            == Some(1)
    }

    pub fn event_tx(&self) -> &mpsc::Sender<AcpEvent> {
        &self.event_tx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::PermissionOption;
    use agent_client_protocol::v1::schema::ToolCallUpdate;
    use pretty_assertions::assert_eq;

    #[test]
    fn one_time_decisions_never_select_persistent_options() {
        let request = RequestPermissionRequest::new(
            SessionId::new("session"),
            ToolCallUpdate::new("tool", Default::default()),
            vec![
                PermissionOption::new("allow", "Allow always", PermissionOptionKind::AllowAlways),
                PermissionOption::new(
                    "reject",
                    "Reject always",
                    PermissionOptionKind::RejectAlways,
                ),
            ],
        );
        for decision in [
            AcpPermissionDecision::AllowOnce,
            AcpPermissionDecision::RejectOnce,
        ] {
            assert_eq!(
                acp_permission_response(&request, decision),
                RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled)
            );
        }
    }
}
