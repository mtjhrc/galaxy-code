//! Persistent ACP transport. The listener owns the live session registry.

use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use anyhow::Result;
use glxy::config::paths::Paths;
use tokio::net::UnixListener;
use tokio_util::compat::TokioAsyncReadCompatExt as _;
use tokio_util::compat::TokioAsyncWriteCompatExt as _;
use tracing::info;

use crate::server::serve;
use crate::server_factory::AcpServer;
use crate::server_factory::AcpServerFactoryConfig;

/// Accept independent clients until explicitly stopped.
pub async fn run_socket(socket_path: PathBuf) -> Result<()> {
    let server = AcpServer::new(AcpServerFactoryConfig {
        data_dir: Paths::data_dir(),
        config_dir: Paths::config_dir(),
    });
    let agent = server.create_agent().await?;

    // Binding signals readiness. Never unlink an existing listener or user file.
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let listener = UnixListener::bind(&socket_path)?;
    let bound = fs_err::symlink_metadata(&socket_path)?;
    info!(path = %socket_path.display(), "listening on unix socket");
    fs_err::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
    loop {
        let (stream, _) = tokio::select! {
            result=listener.accept()=>result?,
            _=terminate.recv()=>break,
            _=interrupt.recv()=>break,
        };
        let (read, write) = stream.into_split();
        let agent = agent.clone();
        tokio::spawn(async move {
            if let Err(err) = serve(agent.clone(), read.compat(), write.compat_write()).await {
                tracing::debug!(%err,"ACP connection ended");
            }
            if let Err(err) = agent.release_empty_sessions().await {
                tracing::warn!(%err,"failed to clean up empty sessions");
            }
        });
    }
    let current = fs_err::symlink_metadata(&socket_path)?;
    if (bound.dev(), bound.ino()) == (current.dev(), current.ino()) {
        fs_err::remove_file(&socket_path)?;
    }
    Ok(())
}
