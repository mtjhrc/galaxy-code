use galaxy_code_executor_client::UnixExecServerConnectArgs;
use std::path::PathBuf;
use std::time::Duration;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_INITIALIZE_TIMEOUT: Duration = Duration::from_secs(10);

/// Parse the two Unix URI forms accepted for live connections.
pub(super) fn unix_args(uri: &str) -> anyhow::Result<UnixExecServerConnectArgs> {
    let socket_path = uri
        .strip_prefix("unixstream://")
        .or_else(|| uri.strip_prefix("unix://"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            anyhow::anyhow!("unsupported executor URI {uri:?}, expected unix:// or unixstream://")
        })?;

    Ok(UnixExecServerConnectArgs {
        socket_path,
        client_name: "session-server".to_string(),
        connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        initialize_timeout: DEFAULT_INITIALIZE_TIMEOUT,
    })
}
