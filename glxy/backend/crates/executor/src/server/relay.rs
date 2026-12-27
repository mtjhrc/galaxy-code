use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_executor_protocol::relay::CHUNK_SIZE;
use galaxy_code_executor_protocol::relay::MAX_STREAMS;
use galaxy_code_executor_protocol::relay::Relay;
use galaxy_code_executor_protocol::relay::Reply;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::net::unix::OwnedReadHalf;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::Mutex;
use tokio::sync::watch;
use tokio::time::timeout;

use crate::rpc::internal_error;
use crate::rpc::invalid_params;

#[derive(Default)]
pub(super) struct Relays {
    next_id: u64,
    sockets: HashMap<u64, (Arc<Socket>, watch::Sender<()>)>,
}

struct Socket {
    reader: Mutex<OwnedReadHalf>,
    writer: Mutex<OwnedWriteHalf>,
}

impl Relays {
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
                let mut reg = registry.lock().await;
                if reg.sockets.len() >= MAX_STREAMS {
                    return Err(invalid_params("relay limit reached".into()));
                }
                reg.next_id += 1;
                let id = reg.next_id;
                let socket = Socket {
                    reader: Mutex::new(reader),
                    writer: Mutex::new(writer),
                };
                reg.sockets
                    .insert(id, (Arc::new(socket), watch::channel(()).0));
                return Ok(Reply::Opened(id));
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
            Relay::Read { id } | Relay::Write { id, .. } => id,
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
