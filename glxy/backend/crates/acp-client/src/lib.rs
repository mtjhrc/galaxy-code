//! Goose-backed client facade for conversational CLI surfaces.

mod goose;

use std::error::Error;
use std::fmt;

pub use crate::goose::GooseAcpClient;
pub use crate::goose::GooseAcpConnectArgs;
pub use crate::goose::GooseAcpPermissionDecision;
pub use crate::goose::GooseAcpPermissionRequest;
pub use crate::goose::GooseAcpRequestHandle;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_acp_protocol::RequestId;
use galaxy_code_acp_protocol::Result as JsonRpcResult;
use galaxy_code_acp_protocol::ServerRequest;
use galaxy_code_acp_protocol::Turn;

pub const DEFAULT_IN_PROCESS_CHANNEL_CAPACITY: usize = 64;

/// TUI-synthesized turn lifecycle events.
///
/// These are NOT SACP protocol messages — they are produced by the TUI's
/// `send_prompt` method to bracket the prompt request/response cycle.
/// The backend does not send these; the TUI creates them so the ChatWidget
/// knows when a turn starts and ends.
#[derive(Debug, Clone)]
pub enum TurnLifecycleEvent {
    Started(Turn),
    Completed(Turn),
}

#[derive(Debug, Clone)]
pub enum AcpEvent {
    Lagged {
        skipped: usize,
    },
    /// A real SACP notification from the backend (agent message chunks,
    /// tool calls, user message replay, etc.).
    SessionNotification(sacp::schema::SessionNotification),
    /// A TUI-synthesized turn lifecycle event (turn started / completed).
    TurnLifecycle(TurnLifecycleEvent),
    PermissionRequest(GooseAcpPermissionRequest),
    ServerRequest(ServerRequest),
    Disconnected {
        message: String,
    },
}

/// Error returned when a typed SACP request fails.
#[derive(Debug)]
pub enum SacpRequestError {
    /// The mpsc channel to the worker task is closed.
    ChannelClosed,
    /// The SACP protocol returned an error.
    Sacp(sacp::Error),
}

impl fmt::Display for SacpRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChannelClosed => write!(f, "SACP client channel is closed"),
            Self::Sacp(err) => write!(f, "SACP request failed: {err}"),
        }
    }
}

impl Error for SacpRequestError {}

#[derive(Clone)]
pub enum AcpRequestHandle {
    Goose(GooseAcpRequestHandle),
}

pub enum AcpClient {
    Goose(GooseAcpClient),
}

impl From<GooseAcpClient> for AcpClient {
    fn from(value: GooseAcpClient) -> Self {
        Self::Goose(value)
    }
}

impl From<GooseAcpRequestHandle> for AcpRequestHandle {
    fn from(value: GooseAcpRequestHandle) -> Self {
        Self::Goose(value)
    }
}

impl AcpRequestHandle {
    /// Send a typed SACP request and receive the typed response.
    ///
    /// This bypasses all legacy `ClientRequest` translation — the request
    /// is forwarded directly to the SACP connection.
    pub async fn send_sacp_request<R>(&self, request: R) -> Result<R::Response, SacpRequestError>
    where
        R: sacp::JsonRpcRequest + Send + 'static,
        R::Response: serde::Serialize + serde::de::DeserializeOwned + Send + 'static,
    {
        match self {
            Self::Goose(handle) => handle.send_sacp_request(request).await,
        }
    }

    /// Send a raw JSON-RPC request by method name without a typed request struct.
    ///
    /// Use this when the calling crate cannot take a compile-time dependency on
    /// the `sacp` git crate (e.g. the TUI uses the workspace path alias).
    pub async fn send_raw_request(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, SacpRequestError> {
        match self {
            Self::Goose(handle) => handle.send_raw_request(method, params).await,
        }
    }

    /// Send a fire-and-forget SACP notification to the backend.
    pub async fn send_sacp_notification<N>(&self, notification: N) -> Result<(), SacpRequestError>
    where
        N: sacp::JsonRpcNotification + Send + 'static,
    {
        match self {
            Self::Goose(handle) => handle.send_sacp_notification(notification).await,
        }
    }

    /// Access the event sender for injecting synthetic events (e.g.
    /// TurnLifecycle) from the TUI side.
    pub fn event_tx(&self) -> &tokio::sync::mpsc::Sender<AcpEvent> {
        match self {
            Self::Goose(handle) => handle.event_tx(),
        }
    }
}

impl AcpClient {
    pub async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> std::io::Result<()> {
        match self {
            Self::Goose(client) => client.resolve_server_request(request_id, result).await,
        }
    }

    pub async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> std::io::Result<()> {
        match self {
            Self::Goose(client) => client.reject_server_request(request_id, error).await,
        }
    }

    pub async fn next_event(&mut self) -> Option<AcpEvent> {
        match self {
            Self::Goose(client) => client.next_event().await,
        }
    }

    pub async fn resolve_permission_request(
        &self,
        request_id: RequestId,
        decision: GooseAcpPermissionDecision,
    ) -> std::io::Result<()> {
        match self {
            Self::Goose(client) => {
                client
                    .resolve_permission_request(request_id, decision)
                    .await
            }
        }
    }

    pub async fn shutdown(self) -> std::io::Result<()> {
        match self {
            Self::Goose(client) => client.shutdown().await,
        }
    }

    pub fn request_handle(&self) -> AcpRequestHandle {
        match self {
            Self::Goose(client) => AcpRequestHandle::Goose(client.request_handle()),
        }
    }
}
