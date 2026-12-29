mod mcp;
mod transfer;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_executor_protocol::relay::CHUNK_SIZE;
use galaxy_code_executor_protocol::relay::MAX_STREAMS;
use galaxy_code_executor_protocol::relay::Relay;
use galaxy_code_executor_protocol::relay::Reply;
use tokio::io::AsyncRead;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWrite;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::Mutex;
use tokio::sync::watch;
use tokio::time::timeout;

use crate::rpc::internal_error;
use crate::rpc::invalid_params;

#[derive(Default)]
pub(super) struct Relays {
    next_id: u64,
    sockets: HashMap<u64, (Arc<Channel>, watch::Sender<()>)>,
}

enum Channel {
    Socket(Socket),
    Transfer(Mutex<transfer::Endpoint>),
}

struct Socket {
    reader: Mutex<Box<dyn AsyncRead + Unpin + Send>>,
    writer: Mutex<Box<dyn AsyncWrite + Unpin + Send>>,
    _owner: Option<mcp::Owner>,
}

impl Relays {
    fn insert(
        &mut self,
        open: impl FnOnce() -> Result<Channel, JSONRPCErrorError>,
    ) -> Result<Reply, JSONRPCErrorError> {
        if self.sockets.len() >= MAX_STREAMS {
            return Err(invalid_params("relay limit reached".into()));
        }
        let socket = open()?;
        self.next_id += 1;
        let id = self.next_id;
        self.sockets
            .insert(id, (Arc::new(socket), watch::channel(()).0));
        Ok(Reply::Opened(id))
    }

    pub(super) async fn request(
        registry: &Mutex<Self>,
        op: Relay,
    ) -> Result<Reply, JSONRPCErrorError> {
        let id = match op {
            Relay::Open { path } => {
                if !path.is_absolute()
                    || path
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
                {
                    return Err(invalid_params(
                        "expected absolute Unix socket path without ..".into(),
                    ));
                }
                let stream = timeout(Duration::from_secs(10), UnixStream::connect(&path))
                    .await
                    .map_err(|_| internal_error("relay connect timed out".into()))?
                    .map_err(|err| internal_error(format!("connect {}: {err}", path.display())))?;
                let (reader, writer) = stream.into_split();
                return registry.lock().await.insert(|| {
                    Ok(Channel::Socket(Socket {
                        reader: Mutex::new(Box::new(reader)),
                        writer: Mutex::new(Box::new(writer)),
                        _owner: None,
                    }))
                });
            }
            Relay::OpenMcp { endpoint } => {
                return registry
                    .lock()
                    .await
                    .insert(|| mcp::open(endpoint).map(Channel::Socket));
            }
            Relay::OpenTransfer { endpoint } => {
                let stream = transfer::Endpoint::open(endpoint)
                    .await
                    .map_err(|e| internal_error(format!("opening transfer: {e}")))?;
                return registry
                    .lock()
                    .await
                    .insert(|| Ok(Channel::Transfer(Mutex::new(stream))));
            }
            Relay::Close { id } => {
                registry
                    .lock()
                    .await
                    .sockets
                    .remove(&id)
                    .ok_or_else(|| invalid_params(format!("unknown relay {id}")))?;
                return Ok(Reply::Done);
            }
            Relay::Read { id } | Relay::Write { id, .. } | Relay::Finish { id } => id,
        };
        let (socket, mut closed) = {
            let reg = registry.lock().await;
            let (socket, tx) = reg
                .sockets
                .get(&id)
                .ok_or_else(|| invalid_params(format!("unknown relay {id}")))?;
            (Arc::clone(socket), tx.subscribe())
        };
        let io = async {
            let socket = match socket.as_ref() {
                Channel::Transfer(endpoint) => {
                    let mut stream = endpoint
                        .try_lock()
                        .map_err(|_| invalid_params("concurrent transfer operation".into()))?;
                    return stream
                        .request(op)
                        .await
                        .map_err(|e| internal_error(e.to_string()));
                }
                Channel::Socket(socket) => socket,
            };
            if matches!(op, Relay::Finish { .. }) {
                return Err(invalid_params("not a transfer".into()));
            }
            if let Relay::Write { data, .. } = op {
                if data.0.len() > CHUNK_SIZE {
                    return Err(invalid_params("oversized relay write".into()));
                }
                let mut writer = socket
                    .writer
                    .try_lock()
                    .map_err(|_| invalid_params("concurrent relay write".into()))?;
                timeout(Duration::from_secs(30), writer.write_all(&data.0))
                    .await
                    .map_err(|_| internal_error("relay write timed out".into()))?
                    .map_err(|err| internal_error(err.to_string()))?;
                Ok(Reply::Done)
            } else {
                let mut reader = socket
                    .reader
                    .try_lock()
                    .map_err(|_| invalid_params("concurrent relay read".into()))?;
                let mut buf = vec![0; CHUNK_SIZE];
                let n = reader
                    .read(&mut buf)
                    .await
                    .map_err(|err| internal_error(err.to_string()))?;
                buf.truncate(n);
                Ok(Reply::Data(buf.into()))
            }
        };
        tokio::select! {
            _ = closed.changed() => Err(internal_error("relay closed".into())),
            result = io => result,
        }
    }
}
