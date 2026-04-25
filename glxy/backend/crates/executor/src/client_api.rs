use std::path::PathBuf;
use std::time::Duration;

/// Connection options for any executor client transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecServerClientConnectOptions {
    pub client_name: String,
    pub initialize_timeout: Duration,
}

/// WebSocket connection arguments for a remote executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteExecServerConnectArgs {
    pub websocket_url: String,
    pub client_name: String,
    pub connect_timeout: Duration,
    pub initialize_timeout: Duration,
}

/// Unix domain socket connection arguments for a local executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnixExecServerConnectArgs {
    pub socket_path: PathBuf,
    pub client_name: String,
    pub connect_timeout: Duration,
    pub initialize_timeout: Duration,
}
