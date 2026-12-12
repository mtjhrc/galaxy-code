#![cfg(unix)]

use std::io::ErrorKind;
use std::time::Duration;

use anyhow::Result;
use anyhow::bail;
use pretty_assertions::assert_eq;
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::time::sleep;
use tokio::time::timeout;

#[tokio::test]
async fn session_exits_when_client_disconnects_and_releases_socket() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("session.sock");
    let mut child = Command::new(env!("CARGO_BIN_EXE_glxy"))
        .env("GLXY_HOME", dir.path())
        .env("GALAXY_PATH_ROOT", dir.path())
        .args(["session", "--socket"])
        .arg(&socket)
        .kill_on_drop(true)
        .spawn()?;
    let stream = timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = child.try_wait()? {
                bail!("session exited before accepting a client with {status}");
            }
            match UnixStream::connect(&socket).await {
                Ok(stream) => return Ok::<_, anyhow::Error>(stream),
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    sleep(Duration::from_millis(10)).await
                }
                Err(err) => return Err(err.into()),
            }
        }
    })
    .await??;
    drop(stream);
    let status = timeout(Duration::from_secs(5), child.wait()).await??;
    assert_eq!(status.code(), Some(0));
    assert!(!socket.try_exists()?);
    Ok(())
}

#[tokio::test]
async fn session_preserves_existing_file_at_socket_path() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("session.sock");
    std::fs::write(&socket, b"keep me")?;
    let output = timeout(
        Duration::from_secs(10),
        Command::new(env!("CARGO_BIN_EXE_glxy"))
            .env("GLXY_HOME", dir.path())
            .env("GALAXY_PATH_ROOT", dir.path())
            .args(["session", "--socket"])
            .arg(&socket)
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    assert!(!output.status.success());
    assert_eq!(std::fs::read(&socket)?, b"keep me");
    Ok(())
}
