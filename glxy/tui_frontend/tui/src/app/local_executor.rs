//! Dial a socket in the TUI's filesystem namespace, only on user command.
use agent_client_protocol::Error;
use galaxy_code_acp_client::AcpRequestHandle;
use galaxy_code_protocol::ThreadId;
use glxy_sdk::custom_requests::ExecutorConnectResponse;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::UnixStream;

pub(super) async fn attach(
    handle: AcpRequestHandle,
    thread_id: ThreadId,
    name: String,
    uri: String,
    root: PathBuf,
) -> Result<ExecutorConnectResponse, Error> {
    let path = uri
        .strip_prefix("unix://")
        .or_else(|| uri.strip_prefix("unixstream://"))
        .filter(|s| Path::new(s).is_absolute())
        .ok_or_else(|| Error::invalid_params().data("expected an absolute unix:///path"))?;
    let stream = tokio::time::timeout(Duration::from_secs(10), UnixStream::connect(path))
        .await
        .map_err(Error::into_internal_error)?
        .map_err(Error::into_internal_error)?;
    let (reader, writer) = stream.into_split();
    handle
        .forward_executor(thread_id.to_string(), name, uri, root, reader, writer)
        .await
}
