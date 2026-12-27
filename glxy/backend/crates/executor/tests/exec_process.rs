#![cfg(unix)]

mod common;

use anyhow::Result;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::RemoteExecServerConnectArgs;
use galaxy_code_executor_protocol::ExecParams;
use galaxy_code_executor_protocol::ProcessId;
use galaxy_code_executor_protocol::ReadResponse;
use pretty_assertions::assert_eq;
use tokio::time::Duration;
use tokio::time::timeout;

use common::exec_server::ExecServerHarness;
use common::exec_server::exec_server;

struct ProcessContext {
    client: ExecServerClient,
    _server: ExecServerHarness,
}

async fn create_process_context() -> Result<ProcessContext> {
    let server = exec_server().await?;
    let client = ExecServerClient::connect_websocket(RemoteExecServerConnectArgs::new(
        server.websocket_url().to_string(),
        "executor-test".to_string(),
    ))
    .await?;
    Ok(ProcessContext {
        client,
        _server: server,
    })
}

async fn poll_until_closed(
    client: &ExecServerClient,
    process_id: &ProcessId,
) -> Result<(String, Option<i32>)> {
    let mut output = String::new();
    let mut exit_code = None;
    let mut after_seq = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let response = client
            .read(galaxy_code_executor_protocol::ReadParams {
                process_id: process_id.clone(),
                after_seq,
                max_bytes: None,
                wait_ms: Some(100),
            })
            .await?;
        for chunk in &response.chunks {
            output.push_str(&String::from_utf8_lossy(&chunk.chunk.0));
            after_seq = Some(chunk.seq);
        }
        if response.exited {
            exit_code = response.exit_code;
        }
        if response.closed {
            break;
        }
        if response.chunks.is_empty() {
            after_seq = response.next_seq.checked_sub(1).or(after_seq);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for process to close"
        );
    }
    Ok((output, exit_code))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_process_starts_and_exits() -> Result<()> {
    let context = create_process_context().await?;
    let process_id = ProcessId::from("proc-1");
    context
        .client
        .exec(ExecParams {
            process_id: process_id.clone(),
            argv: vec!["true".to_string()],
            cwd: std::env::current_dir()?,
            env: Default::default(),
            tty: false,
            editor: false,
            arg0: None,
        })
        .await?;

    let (_, exit_code) = poll_until_closed(&context.client, &process_id).await?;
    assert_eq!(exit_code, Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_process_streams_output() -> Result<()> {
    let context = create_process_context().await?;
    let process_id = ProcessId::from("proc-stream");
    context
        .client
        .exec(ExecParams {
            process_id: process_id.clone(),
            argv: vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "sleep 0.05; printf 'session output\\n'".to_string(),
            ],
            cwd: std::env::current_dir()?,
            env: Default::default(),
            tty: false,
            editor: false,
            arg0: None,
        })
        .await?;

    let (output, exit_code) = poll_until_closed(&context.client, &process_id).await?;
    assert_eq!(output, "session output\n");
    assert_eq!(exit_code, Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_process_write_then_read() -> Result<()> {
    let context = create_process_context().await?;
    let process_id = ProcessId::from("proc-stdin");
    context
        .client
        .exec(ExecParams {
            process_id: process_id.clone(),
            argv: vec![
                "/usr/bin/python3".to_string(),
                "-c".to_string(),
                "import sys; line = sys.stdin.readline(); sys.stdout.write(f'from-stdin:{line}'); sys.stdout.flush()".to_string(),
            ],
            cwd: std::env::current_dir()?,
            env: Default::default(),
            tty: true,
            editor: false,
            arg0: None,
        })
        .await?;

    tokio::time::sleep(Duration::from_millis(200)).await;
    context
        .client
        .write(&process_id, b"hello\n".to_vec())
        .await?;

    let (output, exit_code) = poll_until_closed(&context.client, &process_id).await?;
    assert!(
        output.contains("from-stdin:hello"),
        "unexpected output: {output:?}"
    );
    assert_eq!(exit_code, Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_process_preserves_queued_events_before_read() -> Result<()> {
    let context = create_process_context().await?;
    let process_id = ProcessId::from("proc-queued");
    context
        .client
        .exec(ExecParams {
            process_id: process_id.clone(),
            argv: vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "printf 'queued output\\n'".to_string(),
            ],
            cwd: std::env::current_dir()?,
            env: Default::default(),
            tty: false,
            editor: false,
            arg0: None,
        })
        .await?;

    tokio::time::sleep(Duration::from_millis(200)).await;

    let (output, exit_code) = poll_until_closed(&context.client, &process_id).await?;
    assert_eq!(output, "queued output\n");
    assert_eq!(exit_code, Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_exec_process_reports_transport_disconnect() -> Result<()> {
    let mut context = create_process_context().await?;
    let process_id = ProcessId::from("proc-disconnect");
    context
        .client
        .exec(ExecParams {
            process_id: process_id.clone(),
            argv: vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "sleep 10".to_string(),
            ],
            cwd: std::env::current_dir()?,
            env: Default::default(),
            tty: false,
            editor: false,
            arg0: None,
        })
        .await?;

    context._server.shutdown().await?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let response: ReadResponse = loop {
        let response = timeout(
            Duration::from_millis(200),
            context
                .client
                .read(galaxy_code_executor_protocol::ReadParams {
                    process_id: process_id.clone(),
                    after_seq: None,
                    max_bytes: None,
                    wait_ms: Some(100),
                }),
        )
        .await;

        match response {
            Ok(Ok(response)) if response.failure.is_some() || response.closed => {
                break response;
            }
            Ok(Ok(_)) => {}
            Ok(Err(_)) => {
                // Transport error means connection lost
                break ReadResponse {
                    editor: None,
                    chunks: Vec::new(),
                    next_seq: 0,
                    exited: true,
                    exit_code: None,
                    closed: true,
                    failure: Some("executor transport closed".to_string()),
                };
            }
            Err(_) => {}
        }

        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for disconnect"
        );
    };

    assert!(response.closed || response.failure.is_some());
    Ok(())
}
