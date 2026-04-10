// Goose ACP client - stubbed out until Goose backend integration is complete
// The real implementation needs sacp crate from external

use std::path::PathBuf;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct GooseAppServerConnectArgs {
    pub socket_path: PathBuf,
    pub client_name: String,
    pub client_version: String,
    pub channel_capacity: usize,
}

#[derive(Clone)]
pub struct GooseAppServerRequestHandle {
    _dummy: (),
}

pub struct GooseAppServerClient;

impl GooseAppServerClient {
    pub async fn connect(_args: GooseAppServerConnectArgs) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Goose backend not yet integrated",
        ))
    }

    pub fn request_handle(&self) -> GooseAppServerRequestHandle {
        GooseAppServerRequestHandle { _dummy: () }
    }

    pub async fn request(
        &self,
        _request: crate::ClientRequest,
    ) -> std::io::Result<crate::RequestResult> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Goose backend not yet integrated",
        ))
    }

    pub async fn request_typed<T: serde::de::DeserializeOwned>(
        &self,
        _request: crate::ClientRequest,
    ) -> std::result::Result<T, crate::TypedRequestError> {
        Err(crate::TypedRequestError::Transport {
            method: "stub".to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotConnected, "Goose not integrated"),
        })
    }

    pub async fn notify(&self, _notification: crate::ClientNotification) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Goose backend not yet integrated",
        ))
    }

    pub async fn next_event(&mut self) -> Option<crate::AppServerEvent> {
        None
    }

    pub async fn shutdown(self) -> std::io::Result<()> {
        Ok(())
    }

    pub async fn resolve_server_request(
        &self,
        _request_id: crate::RequestId,
        _result: serde_json::Value,
    ) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Goose not integrated",
        ))
    }

    pub async fn reject_server_request(
        &self,
        _request_id: crate::RequestId,
        _error: crate::JSONRPCErrorError,
    ) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Goose not integrated",
        ))
    }
}

impl GooseAppServerRequestHandle {
    pub async fn request(
        &self,
        _request: crate::ClientRequest,
    ) -> std::io::Result<crate::RequestResult> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Goose backend not yet integrated",
        ))
    }

    pub async fn request_typed<T: serde::de::DeserializeOwned>(
        &self,
        _request: crate::ClientRequest,
    ) -> std::result::Result<T, crate::TypedRequestError> {
        Err(crate::TypedRequestError::Transport {
            method: "stub".to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotConnected, "Goose not integrated"),
        })
    }
}
