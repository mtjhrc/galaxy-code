#![cfg(unix)]

mod common;

use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::RemoteExecServerConnectArgs;
use galaxy_code_executor_protocol::relay::CHUNK_SIZE;
use galaxy_code_executor_protocol::relay::McpEndpoint;
use pretty_assertions::assert_eq;
use serde_json::Value;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::TcpListener;
use tokio::time::timeout;

use common::exec_server::ExecServerHarness;
use common::exec_server::exec_server;

const WAIT: Duration = Duration::from_secs(10);

async fn connect(server: &ExecServerHarness) -> Result<ExecServerClient> {
    Ok(
        ExecServerClient::connect_websocket(RemoteExecServerConnectArgs::new(
            server.websocket_url().to_string(),
            "mcp-test".to_string(),
        ))
        .await?,
    )
}

#[tokio::test]
async fn stdio_relays_both_directions_and_keeps_stderr_separate() -> Result<()> {
    let server = exec_server().await?;
    let client = connect(&server).await?;
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("marker"), "ready\n")?;
    let stream = client
        .open_mcp(McpEndpoint::Stdio {
            command: vec![
                "/bin/sh".into(),
                "-ec".into(),
                r#"
            echo noise >&2
            echo $$ > pid
            cat marker
            printf '%s\n' "$1"
            exec cat
        "#
                .into(),
                "test".into(),
                "literal $HOME".into(),
            ],
            cwd: dir.path().to_owned(),
        })
        .await?;
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    timeout(WAIT, stream.read_line(&mut line))
        .await
        .context("stdio greeting")??;
    assert_eq!(line, "ready\n");
    line.clear();
    timeout(WAIT, stream.read_line(&mut line))
        .await
        .context("stdio greeting")??;
    assert_eq!(line, "literal $HOME\n");
    let payload = vec![b'x'; CHUNK_SIZE + 100];
    let mut data = vec![0; payload.len()];
    timeout(WAIT, stream.write_all(&payload))
        .await
        .context("stdio write")??;
    timeout(WAIT, stream.read_exact(&mut data))
        .await
        .context("stdio read")??;
    assert_eq!(data, payload);
    drop(stream);
    #[cfg(target_os = "linux")]
    {
        let pid = std::fs::read_to_string(dir.path().join("pid"))?;
        let path = std::path::Path::new("/proc").join(pid.trim());
        timeout(WAIT, async {
            while path.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .context("reaping child")?;
    }
    Ok(())
}

#[tokio::test]
async fn invalid_endpoints_are_rejected_before_open() -> Result<()> {
    let server = exec_server().await?;
    let client = connect(&server).await?;
    for endpoint in [
        McpEndpoint::Stdio {
            command: vec![],
            cwd: "/".into(),
        },
        McpEndpoint::Stdio {
            command: vec!["cat".into()],
            cwd: ".".into(),
        },
        McpEndpoint::Http {
            url: "file:///etc/hosts".into(),
        },
        McpEndpoint::Http {
            url: "https://user:password@example.com/".into(),
        },
    ] {
        assert!(client.open_mcp(endpoint).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn http_relay_converts_initialize_between_json_lines_and_http() -> Result<()> {
    let server = exec_server().await?;
    let client = connect(&server).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/mcp", listener.local_addr()?);
    let mut stream = BufReader::new(client.open_mcp(McpEndpoint::Http { url }).await?);
    let request = r#"{"jsonrpc":"2.0","id":13,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#;
    let response = r#"{"jsonrpc":"2.0","id":13,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"local","version":"1"}}}"#;
    stream.write_all(format!("{request}\n").as_bytes()).await?;
    let (socket, _) = timeout(WAIT, listener.accept()).await??;
    let mut socket = BufReader::new(socket);
    let mut headers = String::new();
    timeout(WAIT, async {
        while !headers.ends_with("\r\n\r\n") {
            ensure!(
                socket.read_line(&mut headers).await? != 0,
                "missing HTTP headers"
            );
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    assert!(headers.starts_with("POST /mcp HTTP/1.1\r\n"));
    let length: usize = headers
        .to_ascii_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .context("missing content-length")?
        .parse()?;
    let mut body = vec![0; length];
    timeout(WAIT, socket.read_exact(&mut body)).await??;
    let sent: Value = serde_json::from_slice(&body)?;
    assert_eq!(sent["method"], "initialize");
    assert_eq!(sent["id"], 13);
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{response}",
        response.len()
    );
    socket.write_all(reply.as_bytes()).await?;
    let mut line = String::new();
    timeout(WAIT, stream.read_line(&mut line))
        .await
        .context("stdio greeting")??;
    assert_eq!(
        serde_json::from_str::<Value>(&line)?,
        serde_json::from_str::<Value>(response)?
    );
    Ok(())
}
