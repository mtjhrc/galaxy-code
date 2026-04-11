//! Goose-backed client facade for conversational CLI surfaces.

mod goose;

use std::error::Error;
use std::fmt;
use std::io::Error as IoError;
use std::io::Result as IoResult;

pub use crate::goose::GooseAcpClient;
pub use crate::goose::GooseAcpConnectArgs;
pub use crate::goose::GooseAcpPermissionDecision;
pub use crate::goose::GooseAcpPermissionRequest;
pub use crate::goose::GooseAcpRequestHandle;
use galaxy_code_acp_protocol::ClientNotification;
use galaxy_code_acp_protocol::ClientRequest;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_acp_protocol::RequestId;
use galaxy_code_acp_protocol::Result as JsonRpcResult;
use galaxy_code_acp_protocol::ServerNotification;
use galaxy_code_acp_protocol::ServerRequest;
use serde::de::DeserializeOwned;

pub const DEFAULT_IN_PROCESS_CHANNEL_CAPACITY: usize = 64;

pub type RequestResult = std::result::Result<JsonRpcResult, JSONRPCErrorError>;

#[derive(Debug, Clone)]
pub enum AcpEvent {
    Lagged { skipped: usize },
    ServerNotification(ServerNotification),
    PermissionRequest(GooseAcpPermissionRequest),
    ServerRequest(ServerRequest),
    Disconnected { message: String },
}

#[derive(Debug)]
pub enum TypedRequestError {
    Transport {
        method: String,
        source: IoError,
    },
    Server {
        method: String,
        source: JSONRPCErrorError,
    },
    Deserialize {
        method: String,
        source: serde_json::Error,
    },
}

impl fmt::Display for TypedRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport { method, source } => write!(f, "{method} transport error: {source}"),
            Self::Server { method, source } => write!(f, "{method} failed: {}", source.message),
            Self::Deserialize { method, source } => {
                write!(f, "{method} response decode error: {source}")
            }
        }
    }
}

impl Error for TypedRequestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Transport { source, .. } => Some(source),
            Self::Server { .. } => None,
            Self::Deserialize { source, .. } => Some(source),
        }
    }
}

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
    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        match self {
            Self::Goose(handle) => handle.request(request).await,
        }
    }

    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        match self {
            Self::Goose(handle) => handle.request_typed(request).await,
        }
    }
}

impl AcpClient {
    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        match self {
            Self::Goose(client) => client.request(request).await,
        }
    }

    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        match self {
            Self::Goose(client) => client.request_typed(request).await,
        }
    }

    pub async fn notify(&self, notification: ClientNotification) -> IoResult<()> {
        match self {
            Self::Goose(client) => client.notify(notification).await,
        }
    }

    pub async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> IoResult<()> {
        match self {
            Self::Goose(client) => client.resolve_server_request(request_id, result).await,
        }
    }

    pub async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> IoResult<()> {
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
    ) -> IoResult<()> {
        match self {
            Self::Goose(client) => {
                client
                    .resolve_permission_request(request_id, decision)
                    .await
            }
        }
    }

    pub async fn shutdown(self) -> IoResult<()> {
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

/// Extracts the JSON-RPC method name for diagnostics.
pub(crate) fn request_method_name(request: &ClientRequest) -> String {
    serde_json::to_value(request)
        .ok()
        .and_then(|value| {
            value
                .get("method")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "<unknown>".to_string())
}
