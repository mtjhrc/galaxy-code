//! Single-client ACP transport used by the session command.

use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use anyhow::Result;
use glxy::builtin_extension::register_builtin_extensions;
use glxy::config::paths::Paths;
use tokio::net::UnixListener;
use tokio_util::compat::TokioAsyncReadCompatExt as _;
use tokio_util::compat::TokioAsyncWriteCompatExt as _;
use tokio_util::io::InspectReader;
use tokio_util::sync::CancellationToken;
use tracing::info;

use crate::server::serve;
use crate::server_factory::AcpServer;
use crate::server_factory::AcpServerFactoryConfig;

/// Listen once, then release the session when the TUI closes its connection.
pub async fn run_socket(
    socket_path: PathBuf,
    executors_config_path: Option<PathBuf>,
) -> Result<()> {
    register_builtin_extensions(glxy_mcp::BUILTIN_EXTENSIONS.clone());
    let server = AcpServer::new(AcpServerFactoryConfig {
        executors_config_path,
        data_dir: Paths::data_dir(),
        config_dir: Paths::config_dir(),
    });
    let agent = server.create_agent().await?;

    // Binding signals readiness. Never unlink an existing listener or user file.
    let listener = UnixListener::bind(&socket_path)?;
    let bound = fs_err::symlink_metadata(&socket_path)?;
    info!(path = %socket_path.display(), "listening on unix socket");
    let (stream, _) = listener.accept().await?;
    drop(listener);
    let current = fs_err::symlink_metadata(&socket_path)?;
    if (bound.dev(), bound.ino()) == (current.dev(), current.ino()) {
        fs_err::remove_file(&socket_path)?;
    }

    // SACP keeps its outbound channel open after EOF. End this single-client
    // server when the socket reader has delivered all input.
    let (read, write) = stream.into_split();
    let closed = CancellationToken::new();
    let eof = closed.clone();
    let read = InspectReader::new(read, move |bytes| {
        if bytes.is_empty() {
            eof.cancel();
        }
    });
    tokio::select! {
        result = serve(agent, read.compat(), write.compat_write()) => result,
        () = closed.cancelled() => Ok(()),
    }
}
