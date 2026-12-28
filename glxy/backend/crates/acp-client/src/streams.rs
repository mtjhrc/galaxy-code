//! Only the UI can register an already open stream. A reverse request can
//! never dial a socket, launch a process or select another session's stream.
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

use agent_client_protocol::Error;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use glxy_sdk::custom_requests::*;
use tokio::io::AsyncRead;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWrite;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::AcpRequestHandle;

type Key = (String, String);

struct Endpoint {
    reader: AsyncMutex<Box<dyn AsyncRead + Send + Unpin>>,
    writer: AsyncMutex<Box<dyn AsyncWrite + Send + Unpin>>,
    closed: CancellationToken,
}

#[derive(Clone, Default)]
pub(crate) struct Streams(Arc<Mutex<HashMap<Key, Arc<Endpoint>>>>);

impl Streams {
    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Arc<Endpoint>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn remove(&self, key: &Key) {
        if let Some(stream) = self.entries().remove(key) {
            stream.closed.cancel();
        }
    }

    pub(crate) fn shutdown(&self) {
        for (_, stream) in self.entries().drain() {
            stream.closed.cancel();
        }
    }

    pub(crate) async fn serve(
        &self,
        req: ExecutorStreamRequest,
    ) -> Result<ExecutorStreamResponse, Error> {
        let key = (req.session_id, req.stream_id);
        let endpoint = self
            .entries()
            .get(&key)
            .cloned()
            .ok_or_else(|| Error::invalid_params().data("unknown executor stream"))?;
        let data = match req.operation {
            ExecutorStreamOp::Close => {
                self.remove(&key);
                None
            }
            ExecutorStreamOp::Read => {
                let mut reader = endpoint
                    .reader
                    .try_lock()
                    .map_err(Error::into_internal_error)?;
                let mut buf = vec![0; EXECUTOR_CHUNK];
                let count = tokio::select! {
                    _ = endpoint.closed.cancelled() => 0,
                    result = reader.read(&mut buf) => result.map_err(Error::into_internal_error)?,
                };
                Some(STANDARD.encode(&buf[..count]))
            }
            ExecutorStreamOp::Write(encoded) => {
                if encoded.len() > EXECUTOR_CHUNK.div_ceil(3) * 4 {
                    return Err(Error::invalid_params().data("oversized executor frame"));
                }
                let data = STANDARD
                    .decode(encoded)
                    .map_err(|_| Error::invalid_params())?;
                if data.len() > EXECUTOR_CHUNK {
                    return Err(Error::invalid_params().data("oversized executor frame"));
                }
                let mut writer = endpoint
                    .writer
                    .try_lock()
                    .map_err(Error::into_internal_error)?;
                tokio::select! {
                    biased;
                    _ = endpoint.closed.cancelled() => return Err(Error::invalid_params().data("closed stream")),
                    result = async { writer.write_all(&data).await?; writer.flush().await } => result.map_err(Error::into_internal_error)?,
                }
                None
            }
        };
        Ok(ExecutorStreamResponse { data })
    }
}

/// Remove a registration if the attach request fails or its caller is cancelled.
struct Pending<'a>(&'a Streams, Option<Key>);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if let Some(key) = &self.1 {
            self.0.remove(key);
        }
    }
}

impl AcpRequestHandle {
    pub async fn forward_executor(
        &self,
        session_id: String,
        name: String,
        uri: String,
        root: std::path::PathBuf,
        reader: impl AsyncRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
    ) -> Result<ExecutorConnectResponse, Error> {
        let stream_id = uuid::Uuid::new_v4().to_string();
        let key = (session_id.clone(), stream_id.clone());
        self.streams.entries().insert(
            key.clone(),
            Arc::new(Endpoint {
                reader: AsyncMutex::new(Box::new(reader)),
                writer: AsyncMutex::new(Box::new(writer)),
                closed: CancellationToken::new(),
            }),
        );
        let mut pending = Pending(&self.streams, Some(key));
        let response = self
            .send_request(ExecutorForwardRequest {
                session_id,
                stream_id,
                name,
                uri,
                root,
            })
            .await?;
        pending.1 = None;
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[tokio::test]
    async fn isolates_streams_and_interrupts_blocked_io_on_close() {
        let streams = Streams::default();
        let (local, mut peer) = tokio::io::duplex(4);
        let (reader, writer) = tokio::io::split(local);
        streams.entries().insert(
            ("first".into(), "id".into()),
            Arc::new(Endpoint {
                reader: AsyncMutex::new(Box::new(reader)),
                writer: AsyncMutex::new(Box::new(writer)),
                closed: CancellationToken::new(),
            }),
        );
        let request = |operation| ExecutorStreamRequest {
            session_id: "first".into(),
            stream_id: "id".into(),
            operation,
        };
        assert!(
            streams
                .serve(ExecutorStreamRequest {
                    session_id: "other".into(),
                    ..request(ExecutorStreamOp::Close)
                })
                .await
                .is_err()
        );
        let oversized = STANDARD.encode(vec![0; EXECUTOR_CHUNK + 1]);
        assert!(
            streams
                .serve(request(ExecutorStreamOp::Write(oversized)))
                .await
                .is_err()
        );
        peer.write_all(&[0, 255, 1]).await.unwrap();
        let response = streams
            .serve(request(ExecutorStreamOp::Read))
            .await
            .unwrap();
        assert_eq!(response.data, Some(STANDARD.encode([0, 255, 1])));
        let read = streams.serve(request(ExecutorStreamOp::Read));
        let write = streams.serve(request(ExecutorStreamOp::Write(
            STANDARD.encode(b"blocked"),
        )));
        let close = async {
            let mut first = [0; 4];
            peer.read_exact(&mut first).await.unwrap();
            assert_eq!(first, *b"bloc");
            streams
                .serve(request(ExecutorStreamOp::Close))
                .await
                .unwrap();
        };
        let (read, write, ()) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(biased; read, write, close)
        })
        .await
        .unwrap();
        assert_eq!(read.unwrap().data, Some(String::new()));
        assert!(write.is_err());
        assert!(
            streams
                .serve(request(ExecutorStreamOp::Read))
                .await
                .is_err()
        );
    }
}
