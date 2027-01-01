use galaxy_code_executor_protocol::FS_READ_PROJECT_HINTS_METHOD;
use galaxy_code_executor_protocol::ReadProjectHintsParams;
use galaxy_code_executor_protocol::ReadProjectHintsResponse;

use super::ExecServerClient;
use super::ExecServerError;

impl ExecServerClient {
    pub async fn fs_read_project_hints(
        &self,
        params: ReadProjectHintsParams,
    ) -> Result<ReadProjectHintsResponse, ExecServerError> {
        self.inner
            .client
            .call(FS_READ_PROJECT_HINTS_METHOD, &params)
            .await
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use galaxy_code_acp_protocol::JSONRPCMessage;
    use galaxy_code_acp_protocol::JSONRPCResponse;
    use galaxy_code_executor_protocol::FS_READ_PROJECT_HINTS_METHOD;
    use galaxy_code_executor_protocol::INITIALIZE_METHOD;
    use galaxy_code_executor_protocol::INITIALIZED_METHOD;
    use galaxy_code_executor_protocol::InitializeResponse;
    use galaxy_code_executor_protocol::JsonRpcConnection;
    use galaxy_code_executor_protocol::ReadProjectHintsParams;
    use galaxy_code_executor_protocol::ReadProjectHintsResponse;
    use pretty_assertions::assert_eq;
    use tokio::io::AsyncBufReadExt;
    use tokio::io::AsyncWrite;
    use tokio::io::AsyncWriteExt;
    use tokio::io::BufReader;
    use tokio::io::duplex;
    use tokio::time::Duration;
    use tokio::time::timeout;

    use super::ExecServerClient;
    use crate::client_api::ExecServerClientConnectOptions;

    async fn read_jsonrpc_line<R>(lines: &mut tokio::io::Lines<BufReader<R>>) -> JSONRPCMessage
    where
        R: tokio::io::AsyncRead + Unpin,
    {
        let line = timeout(Duration::from_secs(1), lines.next_line())
            .await
            .expect("json-rpc read should not time out")
            .expect("json-rpc read should succeed")
            .expect("json-rpc connection should stay open");
        serde_json::from_str(&line).expect("json-rpc line should parse")
    }

    async fn write_jsonrpc_line<W>(writer: &mut W, message: JSONRPCMessage)
    where
        W: AsyncWrite + Unpin,
    {
        let encoded = serde_json::to_string(&message).expect("json-rpc message should serialize");
        writer
            .write_all(format!("{encoded}\n").as_bytes())
            .await
            .expect("json-rpc line should write");
    }

    #[tokio::test]
    async fn fs_read_project_hints_round_trips_over_the_wire() {
        let (client_stdin, server_reader) = duplex(1 << 20);
        let (mut server_writer, client_stdout) = duplex(1 << 20);
        let server = tokio::spawn(async move {
            let mut lines = BufReader::new(server_reader).lines();
            let initialize = read_jsonrpc_line(&mut lines).await;
            let request = match initialize {
                JSONRPCMessage::Request(request) if request.method == INITIALIZE_METHOD => request,
                other => panic!("expected initialize request, got {other:?}"),
            };
            write_jsonrpc_line(
                &mut server_writer,
                JSONRPCMessage::Response(JSONRPCResponse {
                    id: request.id,
                    result: serde_json::to_value(InitializeResponse {})
                        .expect("initialize response should serialize"),
                }),
            )
            .await;

            let initialized = read_jsonrpc_line(&mut lines).await;
            match initialized {
                JSONRPCMessage::Notification(notification)
                    if notification.method == INITIALIZED_METHOD => {}
                other => panic!("expected initialized notification, got {other:?}"),
            }

            let hints_request = read_jsonrpc_line(&mut lines).await;
            let request = match hints_request {
                JSONRPCMessage::Request(request) => request,
                other => panic!("expected fs/readProjectHints request, got {other:?}"),
            };
            assert_eq!(request.method, FS_READ_PROJECT_HINTS_METHOD);
            let params: ReadProjectHintsParams =
                serde_json::from_value(request.params.expect("hints params should be set"))
                    .expect("hints params should deserialize");
            assert_eq!(
                params,
                ReadProjectHintsParams {
                    root: PathBuf::from("/tmp/project"),
                }
            );
            write_jsonrpc_line(
                &mut server_writer,
                JSONRPCMessage::Response(JSONRPCResponse {
                    id: request.id,
                    result: serde_json::to_value(ReadProjectHintsResponse {
                        content: Some("# Hints\n".to_string()),
                    })
                    .expect("hints response should serialize"),
                }),
            )
            .await;
        });

        let client = ExecServerClient::connect(
            JsonRpcConnection::from_stream(
                client_stdout,
                client_stdin,
                "test-executor-client".to_string(),
            ),
            ExecServerClientConnectOptions::default(),
        )
        .await
        .expect("client should connect");

        let response = client
            .fs_read_project_hints(ReadProjectHintsParams {
                root: PathBuf::from("/tmp/project"),
            })
            .await
            .expect("hints call should succeed");
        assert_eq!(
            response,
            ReadProjectHintsResponse {
                content: Some("# Hints\n".to_string()),
            }
        );

        drop(client);
        server.await.expect("server task should finish");
    }
}
