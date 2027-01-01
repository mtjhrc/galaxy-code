#![cfg(unix)]

use serde_json::Value;
use serde_json::json;
use std::io::ErrorKind;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;

async fn request(peer: &mut BufReader<UnixStream>, method: &str, params: Value) -> Result<Value> {
    let message = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    peer.write_all(format!("{message}\n").as_bytes()).await?;
    let mut line = String::new();
    timeout(Duration::from_secs(10), peer.read_line(&mut line)).await??;
    let reply: Value = serde_json::from_str(&line)?;
    anyhow::ensure!(reply.get("result").is_some(), "{method} failed: {reply}");
    Ok(reply["result"].clone())
}
use std::time::Duration;

use anyhow::Result;
use anyhow::bail;
use pretty_assertions::assert_eq;
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::time::sleep;
use tokio::time::timeout;

#[tokio::test]
async fn server_accepts_replacement_clients_until_explicit_shutdown() -> Result<()> {
    exercise_session(std::path::Path::new(env!("CARGO_BIN_EXE_glxy")), || Ok(())).await
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn here_starts_executor_after_server_binary_is_unlinked() -> Result<()> {
    let binary = std::path::Path::new(env!("CARGO_BIN_EXE_glxy"));
    let dir = tempfile::tempdir_in(binary.parent().unwrap())?;
    let private_binary = dir.path().join("glxy");
    std::fs::hard_link(binary, &private_binary)?;
    exercise_session(&private_binary, || std::fs::remove_file(&private_binary)).await
}

async fn exercise_session(
    binary: &std::path::Path,
    before_here: impl FnOnce() -> std::io::Result<()>,
) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("session.sock");
    let root = dir.path();
    std::fs::create_dir(root.join("galaxy"))?;
    std::fs::write(
        root.join("galaxy/backend_config.toml"),
        "provider='openai'\nmodel='test'\nopenai_host='http://127.0.0.1:9'\ndisable_keyring=true\nopenai_api_key='env(MOCK_KEY)'\n",
    )?;
    let mut child = Command::new(binary)
        .env("HOME", dir.path())
        .env("XDG_DATA_HOME", root)
        .env("XDG_STATE_HOME", root)
        .env("MOCK_KEY", "test")
        .env("XDG_CONFIG_HOME", dir.path())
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
    let init = json!({"protocolVersion":1,"clientCapabilities":{"subagents":{}}});
    let mut laptop = BufReader::new(stream);
    request(&mut laptop, "initialize", init.clone()).await?;
    let session = request(
        &mut laptop,
        "session/new",
        json!({"cwd":root,"mcpServers":[]}),
    )
    .await?;
    let id = &session["sessionId"];
    before_here()?;
    request(
        &mut laptop,
        "_glxy/executor/start",
        json!({"sessionId":id,"name":"local","target":{"here":root}}),
    )
    .await?;
    request(
        &mut laptop,
        "_glxy/executor/cd",
        json!({"sessionId":id,"name":"local","path":"galaxy"}),
    )
    .await?;
    let params = json!({"sessionId":id});
    let before = request(&mut laptop, "_glxy/executor/list", params.clone()).await?;
    let executor = &before["executors"][0]["executor"];
    assert!(executor.is_string());
    let permissions = request(
        &mut laptop,
        "_glxy/executor/permissions",
        json!({"sessionId":id,"change":{"executor":executor,"permission":"allow"}}),
    )
    .await?;
    drop(laptop);

    let mut phone = BufReader::new(UnixStream::connect(&socket).await?);
    request(&mut phone, "initialize", init).await?;
    request(
        &mut phone,
        "session/load",
        json!({"sessionId":id,"cwd":root,"mcpServers":[]}),
    )
    .await?;
    assert_eq!(
        request(&mut phone, "_glxy/executor/list", params.clone()).await?,
        before
    );
    assert_eq!(
        request(&mut phone, "_glxy/executor/permissions", params.clone()).await?,
        permissions
    );
    request(&mut phone, "session/close", params).await?;
    drop(phone);
    let pid = child
        .id()
        .ok_or_else(|| anyhow::anyhow!("session server exited"))?;
    // SAFETY: this is our own unreaped child process.
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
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
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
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
