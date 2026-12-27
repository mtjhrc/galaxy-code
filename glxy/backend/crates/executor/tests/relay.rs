#![cfg(unix)]

use std::path::Path;
use std::time::Duration;

use galaxy_code_acp_protocol::FsReadFileParams;
use galaxy_code_executor::run_main_with_listen_url;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::UnixExecServerConnectArgs;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use pretty_assertions::assert_eq;
use tokio::time::timeout;

fn args(path: &Path) -> UnixExecServerConnectArgs {
    UnixExecServerConnectArgs {
        socket_path: path.into(),
        client_name: "relay-test".into(),
        connect_timeout: Duration::from_secs(2),
        initialize_timeout: Duration::from_secs(2),
    }
}

#[tokio::test]
async fn nested_relay_keeps_parent_live_and_transfers_multiple_chunks() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("executor.sock");
    let url = format!("unix://{}", socket.display());
    let server = tokio::spawn(async move { run_main_with_listen_url(&url).await });
    timeout(Duration::from_secs(2), async {
        while !socket.exists() {
            assert!(!server.is_finished(), "failed to bind executor socket");
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let parent = ExecServerClient::connect_unix(args(&socket)).await?;
    let child = parent.connect_via(args(&socket)).await?;
    let nested = child.connect_via(args(&socket)).await?;
    let path = dir.path().join("large");
    tokio::fs::write(&path, vec![42; 100_000]).await?;
    let read = FsReadFileParams {
        path: AbsolutePathBuf::try_from(path)?,
    };
    let (a, b) = timeout(Duration::from_secs(5), async {
        tokio::try_join!(parent.fs_read_file(read.clone()), nested.fs_read_file(read))
    })
    .await??;
    assert_eq!(a, b);
    assert!(
        child
            .connect_via(args(&dir.path().join("missing")))
            .await
            .is_err()
    );
    let mut lifetime = nested.connection_lifetime();
    parent.close();
    assert!(
        timeout(Duration::from_secs(3), lifetime.changed())
            .await?
            .is_err()
    );
    // The local path still works, but a dead parent must never dial it locally.
    assert!(parent.connect_via(args(&socket)).await.is_err());
    ExecServerClient::connect_unix(args(&socket)).await?;
    server.abort();
    Ok(())
}
