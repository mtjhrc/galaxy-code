//! Bridge an executor to one ACP client. Acknowledging each bounded chunk
//! independently in each direction keeps a blocked reader off the dispatcher.
use agent_client_protocol::Client;
use agent_client_protocol::ConnectionTo;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::ExecServerClientConnectOptions;
use galaxy_code_executor_protocol::JsonRpcConnection;
use glxy_sdk::custom_requests::ExecutorForwardRequest;
use glxy_sdk::custom_requests::ExecutorStreamOp;
use glxy_sdk::custom_requests::ExecutorStreamRequest;
use glxy_sdk::custom_requests::EXECUTOR_CHUNK;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;

struct Stream {
    cx: ConnectionTo<Client>,
    session_id: String,
    stream_id: String,
}

impl Stream {
    async fn request(&self, operation: ExecutorStreamOp) -> Result<Option<String>> {
        let reply = self
            .cx
            .send_request(ExecutorStreamRequest {
                session_id: self.session_id.clone(),
                stream_id: self.stream_id.clone(),
                operation,
            })
            .block_task()
            .await?;
        Ok(reply.data)
    }

    async fn pump(&self, pipe: tokio::io::DuplexStream) -> Result<()> {
        let (mut reader, mut writer) = tokio::io::split(pipe);
        let upload = async {
            let mut buf = vec![0; EXECUTOR_CHUNK];
            loop {
                let count = reader.read(&mut buf).await?;
                if count == 0 {
                    return Ok(());
                }
                let op = ExecutorStreamOp::Write(STANDARD.encode(&buf[..count]));
                ensure!(
                    self.request(op).await?.is_none(),
                    "unexpected executor write reply"
                );
            }
        };
        let download = async {
            loop {
                let encoded = self
                    .request(ExecutorStreamOp::Read)
                    .await?
                    .context("missing executor data")?;
                if encoded.is_empty() {
                    return Ok(());
                }
                ensure!(
                    encoded.len() <= EXECUTOR_CHUNK.div_ceil(3) * 4,
                    "oversized executor frame"
                );
                let bytes = STANDARD.decode(encoded)?;
                ensure!(bytes.len() <= EXECUTOR_CHUNK, "oversized executor frame");
                writer.write_all(&bytes).await?;
            }
        };
        tokio::select! {
            result = upload => result,
            result = download => result,
        }
    }
}

pub(super) async fn connect(
    cx: ConnectionTo<Client>,
    req: &ExecutorForwardRequest,
) -> Result<ExecServerClient> {
    let stream = Stream {
        cx,
        session_id: req.session_id.clone(),
        stream_id: req.stream_id.clone(),
    };
    let (client, pipe) = tokio::io::duplex(EXECUTOR_CHUNK);
    // Also interrupt a blocked write on disconnect or a cancelled handshake.
    let stop = tokio_util::sync::CancellationToken::new();
    let guard = stop.clone().drop_guard();
    tokio::spawn(async move {
        tokio::select! {
            _ = stop.cancelled() => {},
            result = stream.pump(pipe) => if let Err(err) = result {
                tracing::debug!(%err, "executor stream ended");
            },
        }
        if let Err(err) = stream.request(ExecutorStreamOp::Close).await {
            tracing::debug!(%err, "executor stream close failed");
        }
    });
    let (reader, writer) = tokio::io::split(client);
    let client = ExecServerClient::connect(
        JsonRpcConnection::from_stream(reader, writer, "forwarded executor".into()),
        ExecServerClientConnectOptions {
            client_name: "session-server".into(),
            initialize_timeout: Duration::from_secs(10),
        },
    )
    .await?;
    let mut lifetime = client.connection_lifetime();
    tokio::spawn(async move {
        let _ = lifetime.changed().await;
        drop(guard);
    });
    Ok(client)
}
