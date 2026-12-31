//! Copy binary chunks directly between two live routes. Authorize the pair
//! before opening either endpoint and never put the payload in model context.
use super::connections::Target;
use super::ToolRouter;
use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_protocol::relay::Relay;
use galaxy_code_executor_protocol::relay::Reply;
use galaxy_code_executor_protocol::relay::TransferEndpoint;
use glxy::agents::ToolCallContext;
use glxy_sdk::custom_requests::ExecutorPermission;
use rmcp::model::JsonObject;
use rmcp::model::Tool;
use serde::Deserialize;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Transfer {
    /// Source ID from list_executors.
    from_executor: String,
    /// Destination ID from list_executors.
    to_executor: String,
    /// Read a regular file or the stdout of a new shell command.
    source: Endpoint,
    /// Create a file or pipe into a new shell command's stdin.
    destination: Endpoint,
    /// Replace an existing destination file on success. Defaults to false.
    #[serde(default)]
    overwrite: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Endpoint {
    Path(String),
    Command(String),
}

pub(super) fn tool() -> Tool {
    Tool::new("transfer", "Stream bytes across two executor IDs. Each endpoint is {path: ...} or {command: ...} relative to that executor's cwd. Use tar commands for directories. Returns byte count and up to 8 KiB of destination command stdout. File targets are published only after success. Commands can have partial effects.", super::tool_schema::<Transfer>())
}

struct Lease {
    client: ExecServerClient,
    id: u64,
}

impl Lease {
    async fn open(target: &Target, endpoint: TransferEndpoint) -> Result<Self> {
        let client = target.handle.client.clone();
        // Keep ownership of pending opens if the caller cancels mid-handshake.
        tokio::spawn(async move {
            let Reply::Opened(id) = client.relay(Relay::OpenTransfer { endpoint }).await? else {
                bail!("invalid transfer open response");
            };
            Ok(Self { client, id })
        })
        .await?
    }

    async fn read(&self) -> Result<galaxy_code_executor_protocol::ByteChunk> {
        let Reply::Data(data) = self
            .client
            .relay(Relay::Read { id: self.id })
            .await
            .context("read source")?
        else {
            bail!("invalid transfer read response");
        };
        ensure!(
            data.0.len() <= galaxy_code_executor_protocol::relay::CHUNK_SIZE,
            "oversized source chunk"
        );
        Ok(data)
    }

    async fn finish(&self) -> Result<(String, bool)> {
        let Reply::Finished { output, truncated } =
            self.client.relay(Relay::Finish { id: self.id }).await?
        else {
            bail!("invalid transfer completion response");
        };
        Ok((output, truncated))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let client = self.client.clone();
        let id = self.id;
        tokio::spawn(async move {
            if let Err(err) = client.relay(Relay::Close { id }).await {
                tracing::debug!(%err,id,"transfer stream closed");
            }
        });
    }
}

impl ToolRouter {
    pub(super) async fn transfer(
        &self,
        ctx: &ToolCallContext,
        args: Option<JsonObject>,
        cancel: CancellationToken,
    ) -> Result<Value> {
        let input = Value::Object(args.context("missing transfer arguments")?);
        let req: Transfer = serde_json::from_value(input.clone())?;
        ensure!(
            req.from_executor != req.to_executor,
            "transfer requires two different executors"
        );
        let (from, to) = {
            let routes = self.connections.routes.read().await;
            (
                routes
                    .get(&req.from_executor)
                    .context("unknown source executor")?,
                routes
                    .get(&req.to_executor)
                    .context("unknown destination executor")?,
            )
        };
        let src = from.cwd();
        let dst = to.cwd();
        let path = |base: &std::path::Path, value: &str| {
            ensure!(
                !value.is_empty() && !value.starts_with("editor:"),
                "expected a file path"
            );
            self.resolve_path(base, value)
        };
        let source = match req.source {
            Endpoint::Path(p) => TransferEndpoint::ReadFile {
                path: path(&src, &p)?,
            },
            Endpoint::Command(command) => TransferEndpoint::Produce {
                cwd: src.clone(),
                command,
            },
        };
        let destination = match req.destination {
            Endpoint::Path(p) => TransferEndpoint::WriteFile {
                path: path(&dst, &p)?,
                overwrite: req.overwrite,
            },
            Endpoint::Command(command) => {
                ensure!(
                    !req.overwrite,
                    "overwrite is valid only for a destination file"
                );
                TransferEndpoint::Consume {
                    cwd: dst.clone(),
                    command,
                }
            }
        };
        let needs_approval = || {
            [&from, &to]
                .iter()
                .any(|t| *t.permission.read().unwrap() == ExecutorPermission::Ask)
        };
        let prompted = needs_approval();
        if prompted {
            let title = format!(
                "Transfer from {:?} ({}) to {:?} ({})",
                from.handle.name, from.id, to.handle.name, to.id
            );
            let details = json!({"source_cwd":src,"destination_cwd":dst,"arguments":input});
            tokio::select! {
                _ = cancel.cancelled() => bail!("transfer cancelled"),
                outcome = self.request_approval(ctx,title,details) => outcome?,
            }
        }
        ensure!(!cancel.is_cancelled(), "transfer cancelled");
        let mut from_closed = from.handle.client.connection_lifetime();
        let mut to_closed = to.handle.client.connection_lifetime();
        let pump = async {
            let _guard = if matches!(destination, TransferEndpoint::WriteFile { .. }) {
                Some(to.file_lock.lock().await)
            } else {
                None
            };
            {
                let routes = self.connections.routes.read().await;
                ensure!(
                    routes.get(&from.id).is_some() && routes.get(&to.id).is_some(),
                    "executor disconnected"
                );
                ensure!(
                    prompted || !needs_approval(),
                    "executor permission changed, retry transfer"
                );
                ensure!(
                    src == from.cwd() && dst == to.cwd(),
                    "working directory changed, retry transfer"
                );
            }
            let reader = Lease::open(&from, source).await.context("open source")?;
            let writer = Lease::open(&to, destination)
                .await
                .context("open destination")?;
            let mut bytes = 0u64;
            loop {
                let data = reader.read().await?;
                if data.0.is_empty() {
                    break;
                }
                let n = data.0.len();
                ensure!(
                    matches!(
                        writer
                            .client
                            .relay(Relay::Write {
                                id: writer.id,
                                data
                            })
                            .await
                            .context("write destination")?,
                        Reply::Done
                    ),
                    "invalid transfer write response"
                );
                bytes += n as u64;
            }
            reader.finish().await.context("finish source")?;
            let (output, truncated) = writer.finish().await.context("finish destination")?;
            Ok(json!({"bytes":bytes,"output":output,"truncated":truncated}))
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("transfer cancelled"),
            _ = from_closed.changed() => bail!("source disconnected"),
            _ = to_closed.changed() => bail!("destination disconnected"),
            result = tokio::time::timeout(Duration::from_secs(300),pump) => result.context("transfer timed out")?,
        }
    }
}

/// Read a regular file after the caller has authorized its executor route.
pub(super) async fn read_bounded(
    target: &Target,
    path: std::path::PathBuf,
    limit: usize,
) -> Result<Vec<u8>> {
    let reader = Lease::open(target, TransferEndpoint::ReadFile { path }).await?;
    let mut bytes = Vec::new();
    loop {
        let data = reader.read().await?;
        if data.0.is_empty() {
            break;
        }
        ensure!(
            bytes.len() + data.0.len() <= limit,
            "Image exceeds {limit} bytes"
        );
        bytes.extend_from_slice(&data.0);
    }
    reader.finish().await?;
    Ok(bytes)
}
