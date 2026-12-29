use galaxy_code_executor_protocol::JsonRpcConnection;
use galaxy_code_executor_protocol::relay::CHUNK_SIZE;
use galaxy_code_executor_protocol::relay::METHOD;
use galaxy_code_executor_protocol::relay::McpEndpoint;
use galaxy_code_executor_protocol::relay::Relay;
use galaxy_code_executor_protocol::relay::Reply;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::ExecServerClient;
use super::ExecServerClientConnectOptions;
use super::ExecServerError;
use crate::UnixExecServerConnectArgs;

impl ExecServerClient {
    /// Dial in this executor's namespace. Each child has its own RPC IDs,
    /// process registrations and handshake, including for nested relays.
    pub async fn connect_via(
        &self,
        args: UnixExecServerConnectArgs,
    ) -> Result<Self, ExecServerError> {
        let path = args.socket_path.clone();
        let label = format!("relayed executor {}", path.display());
        let stream = timeout(args.connect_timeout, self.open_relay(Relay::Open { path }))
            .await
            .map_err(|_| ExecServerError::UnixConnectTimeout {
                path: args.socket_path.clone(),
                timeout: args.connect_timeout,
            })??;
        let (reader, writer) = tokio::io::split(stream);
        Self::connect(
            JsonRpcConnection::from_stream(reader, writer, label),
            ExecServerClientConnectOptions {
                client_name: args.client_name,
                initialize_timeout: args.initialize_timeout,
            },
        )
        .await
    }

    /// Return an MCP JSON-lines stream. The executor opens and owns the
    /// child process or HTTP session until this stream is dropped.
    pub async fn open_mcp(
        &self,
        endpoint: McpEndpoint,
    ) -> Result<tokio::io::DuplexStream, ExecServerError> {
        self.open_relay(Relay::OpenMcp { endpoint }).await
    }

    async fn open_relay(&self, op: Relay) -> Result<tokio::io::DuplexStream, ExecServerError> {
        let parent = self.clone();
        let (ready, opened) = oneshot::channel();
        let (stream, relay) = tokio::io::duplex(CHUNK_SIZE);
        // Keep ownership of the open request even when the caller cancels.
        tokio::spawn(async move {
            let id = match parent.relay(op).await {
                Ok(Reply::Opened(id)) => id,
                Ok(_) => {
                    let _ = ready.send(Err(ExecServerError::Protocol(
                        "invalid relay open reply".into(),
                    )));
                    return;
                }
                Err(err) => {
                    let _ = ready.send(Err(err));
                    return;
                }
            };
            if ready.send(Ok(())).is_ok()
                && let Err(err) = parent.forward(id, relay).await
            {
                tracing::debug!(%err, id, "executor relay ended");
            }
            if let Err(err) = parent.relay(Relay::Close { id }).await {
                tracing::debug!(%err, id, "failed to close relay");
            }
        });
        opened.await.map_err(|_| ExecServerError::Closed)??;
        Ok(stream)
    }

    pub async fn relay(&self, op: Relay) -> Result<Reply, ExecServerError> {
        Ok(self.inner.client.call(METHOD, &op).await?)
    }

    async fn forward(
        &self,
        id: u64,
        stream: tokio::io::DuplexStream,
    ) -> Result<(), ExecServerError> {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let upload = async {
            let mut buf = vec![0; CHUNK_SIZE];
            loop {
                let n = reader
                    .read(&mut buf)
                    .await
                    .map_err(|err| ExecServerError::Protocol(err.to_string()))?;
                if n == 0 {
                    return Ok(());
                }
                if !matches!(
                    self.relay(Relay::Write {
                        id,
                        data: buf[..n].to_vec().into()
                    })
                    .await?,
                    Reply::Done
                ) {
                    return Err(ExecServerError::Protocol(
                        "invalid relay write reply".into(),
                    ));
                }
            }
        };
        let download = async {
            loop {
                let Reply::Data(data) = self.relay(Relay::Read { id }).await? else {
                    return Err(ExecServerError::Protocol("invalid relay read reply".into()));
                };
                if data.0.is_empty() {
                    return Ok(());
                }
                writer
                    .write_all(&data.0)
                    .await
                    .map_err(|err| ExecServerError::Protocol(err.to_string()))?;
            }
        };
        tokio::select! {
            result = upload => result,
            result = download => result,
        }
    }
}
