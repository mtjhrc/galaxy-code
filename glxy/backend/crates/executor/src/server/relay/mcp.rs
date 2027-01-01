//! Open MCP transports on the executor. Only JSON lines cross the relay.
use std::process::Stdio;
use std::time::Duration;

use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_executor_protocol::relay::CHUNK_SIZE;
use galaxy_code_executor_protocol::relay::McpEndpoint;
use galaxy_code_utils_pty::process_group::kill_process_group;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::Transport;
use rmcp::transport::async_rw::AsyncRwTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use tokio::io::DuplexStream;
use tokio::process::Child;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use super::Socket;
use crate::rpc::internal_error;
use crate::rpc::invalid_params;

pub(super) enum Owner {
    Stdio(Option<Child>),
    Http(JoinHandle<()>),
}

impl Drop for Owner {
    fn drop(&mut self) {
        match self {
            Self::Stdio(child) => {
                let Some(mut child) = child.take() else {
                    return;
                };
                // The unreaped leader reserves the group ID. Don't resolve
                // the child's current group, which it could have changed.
                if let Some(pid) = child.id()
                    && let Err(err) = kill_process_group(pid)
                {
                    tracing::warn!(%err, pid, "failed to stop MCP process group");
                }
                // Reap the child promptly even when no further children exit.
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move {
                        if let Err(err) = child.kill().await {
                            tracing::warn!(%err,"failed to reap MCP process");
                        }
                    });
                }
            }
            Self::Http(task) => task.abort(),
        }
    }
}

pub(super) fn open(endpoint: McpEndpoint) -> Result<Socket, JSONRPCErrorError> {
    match endpoint {
        McpEndpoint::Stdio { command, cwd } => {
            let (program, args) = command
                .split_first()
                .filter(|(program, _)| !program.is_empty())
                .ok_or_else(|| invalid_params("expected a nonempty MCP command".into()))?;
            if !cwd.is_absolute() {
                return Err(invalid_params(
                    "expected an absolute MCP working directory".into(),
                ));
            }
            let mut child = Command::new(program)
                .args(args)
                .current_dir(cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .map_err(|err| {
                    if err.kind() == std::io::ErrorKind::NotFound {
                        internal_error(format!("Cannot start MCP executable {program:?}: {err}. Check the working directory and executor PATH with command -v. Verify the CLI's MCP subcommand with --help and pass each argument separately."))
                    } else {
                        internal_error(format!("start MCP command: {err}"))
                    }
                })?;
            let reader = child
                .stdout
                .take()
                .ok_or_else(|| internal_error("missing MCP stdout".into()))?;
            let writer = child
                .stdin
                .take()
                .ok_or_else(|| internal_error("missing MCP stdin".into()))?;
            Ok(Socket {
                reader: Mutex::new(Box::new(reader)),
                writer: Mutex::new(Box::new(writer)),
                _owner: Some(Owner::Stdio(Some(child))),
            })
        }
        McpEndpoint::Http { url } => {
            let uri =
                reqwest::Url::parse(&url).map_err(|_| invalid_params("invalid MCP URL".into()))?;
            if !matches!(uri.scheme(), "http" | "https")
                || !uri.username().is_empty()
                || uri.password().is_some()
                || uri.fragment().is_some()
            {
                return Err(invalid_params(
                    "expected an HTTP(S) URL without userinfo or a fragment".into(),
                ));
            }
            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|err| internal_error(format!("create MCP HTTP client: {err}")))?;
            let (stream, bridge) = tokio::io::duplex(CHUNK_SIZE);
            let task = tokio::spawn(async move {
                if let Err(err) = forward_http(client, uri, bridge).await {
                    tracing::warn!(%err, "MCP HTTP relay ended");
                }
            });
            let (reader, writer) = tokio::io::split(stream);
            Ok(Socket {
                reader: Mutex::new(Box::new(reader)),
                writer: Mutex::new(Box::new(writer)),
                _owner: Some(Owner::Http(task)),
            })
        }
    }
}

async fn forward_http(
    client: reqwest::Client,
    uri: reqwest::Url,
    stream: DuplexStream,
) -> std::io::Result<()> {
    let (reader, writer) = tokio::io::split(stream);
    let mut lines = AsyncRwTransport::new_server(reader, writer);
    let mut http = StreamableHttpClientTransport::with_client(
        client,
        StreamableHttpClientTransportConfig::with_uri(uri.to_string()),
    );
    loop {
        tokio::select! {
            outbound = lines.receive() => match outbound {
                Some(message) => http.send(message).await.map_err(std::io::Error::other)?,
                None => break,
            },
            inbound = http.receive() => match inbound {
                Some(message) => lines.send(message).await?,
                None => break,
            },
        }
    }
    http.close().await.map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_program_reports_executable_and_launch_guidance() {
        let cwd = tempfile::tempdir().unwrap();
        let Err(error) = open(McpEndpoint::Stdio {
            command: vec!["./missing-program".into(), "private-argument".into()],
            cwd: cwd.path().to_owned(),
        }) else {
            panic!("unexpectedly started missing program");
        };
        assert!(error.message.contains("./missing-program"));
        assert!(error.message.contains("command -v"));
        assert!(!error.message.contains("private-argument"));
    }
}
