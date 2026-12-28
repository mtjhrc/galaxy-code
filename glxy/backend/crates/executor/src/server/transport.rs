use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;

use galaxy_code_executor_protocol::JsonRpcConnection;
use tokio::net::TcpListener;
use tokio::net::UnixListener;
use tokio_tungstenite::accept_async;
use tracing::warn;

use crate::server::processor::run_connection;

pub const DEFAULT_LISTEN_URL: &str = "ws://127.0.0.1:0";

/// A single stdio connection, a WebSocket TCP address or a Unix domain
/// socket path.
#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) enum ListenAddress {
    Stdio,
    WebSocket(SocketAddr),
    Unix(PathBuf),
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ExecServerListenUrlParseError {
    UnsupportedListenUrl(String),
    InvalidWebSocketListenUrl(String),
}

impl std::fmt::Display for ExecServerListenUrlParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecServerListenUrlParseError::UnsupportedListenUrl(listen_url) => write!(
                f,
                "unsupported --listen URL `{listen_url}`; expected `stdio://`, `ws://IP:PORT` or `unix:///path`"
            ),
            ExecServerListenUrlParseError::InvalidWebSocketListenUrl(listen_url) => write!(
                f,
                "invalid websocket --listen URL `{listen_url}`; expected `ws://IP:PORT`"
            ),
        }
    }
}

impl std::error::Error for ExecServerListenUrlParseError {}

pub(crate) fn parse_listen_url(
    listen_url: &str,
) -> Result<ListenAddress, ExecServerListenUrlParseError> {
    if listen_url == "stdio://" {
        return Ok(ListenAddress::Stdio);
    }
    if let Some(socket_addr) = listen_url.strip_prefix("ws://") {
        return socket_addr
            .parse::<SocketAddr>()
            .map(ListenAddress::WebSocket)
            .map_err(|_| {
                ExecServerListenUrlParseError::InvalidWebSocketListenUrl(listen_url.to_string())
            });
    }

    if let Some(path) = listen_url.strip_prefix("unix://") {
        return Ok(ListenAddress::Unix(PathBuf::from(path)));
    }

    Err(ExecServerListenUrlParseError::UnsupportedListenUrl(
        listen_url.to_string(),
    ))
}

pub(crate) async fn run_transport(
    listen_url: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match parse_listen_url(listen_url)? {
        ListenAddress::Stdio => {
            run_connection(JsonRpcConnection::from_stream(
                tokio::io::stdin(),
                tokio::io::stdout(),
                "stdio".into(),
            ))
            .await;
            Ok(())
        }
        ListenAddress::WebSocket(addr) => run_websocket_listener(addr).await,
        ListenAddress::Unix(path) => run_unix_listener(&path).await,
    }
}

async fn run_websocket_listener(
    bind_address: SocketAddr,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let listener = TcpListener::bind(bind_address).await?;
    let local_addr = listener.local_addr()?;
    tracing::info!("executor listening on ws://{local_addr}");
    println!("ws://{local_addr}");

    loop {
        let (stream, peer_addr) = listener.accept().await?;
        tokio::spawn(async move {
            match accept_async(stream).await {
                Ok(websocket) => {
                    run_connection(JsonRpcConnection::from_websocket(
                        websocket,
                        format!("executor websocket {peer_addr}"),
                    ))
                    .await;
                }
                Err(err) => {
                    warn!("failed to accept executor websocket connection from {peer_addr}: {err}");
                }
            }
        });
    }
}

async fn run_unix_listener(
    socket_path: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Remove stale socket file if it exists.
    if socket_path.exists() {
        std::fs::remove_file(socket_path)?;
    }

    let listener = UnixListener::bind(socket_path)?;
    tracing::info!("executor listening on unix://{}", socket_path.display());
    println!("unix://{}", socket_path.display());

    loop {
        let (stream, _peer_addr) = listener.accept().await?;
        let label = format!("executor unix {}", socket_path.display());
        let (reader, writer) = stream.into_split();
        tokio::spawn(async move {
            run_connection(JsonRpcConnection::from_stream(reader, writer, label)).await;
        });
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod transport_tests;
