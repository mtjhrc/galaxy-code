use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::InitializeResponse;
use agent_client_protocol::v1::schema::ListSessionsRequest;
use color_eyre::Result;
use galaxy_code_acp_client::AcpClient;
use galaxy_code_acp_client::AcpConnectArgs;
use galaxy_code_acp_client::DEFAULT_CHANNEL_CAPACITY;
use glxy_sdk::custom_requests::ExecutorListRequest;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::UnixListener;

#[tokio::test]
async fn malformed_executor_list_is_an_error_and_next_request_still_works() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("session.sock");
    let listener = UnixListener::bind(&socket)?;
    let server = async {
        let (stream, _) = listener.accept().await?;
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        for (method, result) in [
            (
                "initialize",
                json!(InitializeResponse::new(ProtocolVersion::V1)),
            ),
            (
                "_glxy/executor/list",
                json!({"executors": [{"name": "local"}]}),
            ),
            ("_glxy/executor/list", json!({"executors": []})),
        ] {
            let line = lines
                .next_line()
                .await?
                .ok_or_else(|| color_eyre::eyre::eyre!("missing {method}"))?;
            let request: serde_json::Value = serde_json::from_str(&line)?;
            assert_eq!(request["method"], json!(method));
            let response = json!({"jsonrpc": "2.0", "id": request["id"], "result": result});
            write.write_all(format!("{response}\n").as_bytes()).await?;
        }
        assert_eq!(lines.next_line().await?, None);
        Ok::<_, color_eyre::Report>(())
    };
    let client = async {
        let client = AcpClient::connect(AcpConnectArgs {
            socket_path: socket,
            client_name: "test".to_string(),
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        })
        .await?;
        let handle = client.request_handle();
        // The server advertised no listing capability. Only executor requests
        // should reach the socket after initialization.
        let error = handle
            .send_request(ListSessionsRequest::new())
            .await
            .unwrap_err();
        assert_eq!(
            error.code,
            agent_client_protocol::ErrorCode::METHOD_NOT_FOUND
        );
        assert!(
            handle
                .send_request(ExecutorListRequest {
                    session_id: "test".into()
                })
                .await
                .is_err()
        );
        let response = handle
            .send_request(ExecutorListRequest {
                session_id: "test".into(),
            })
            .await?;
        assert!(response.executors.is_empty());
        client.shutdown().await?;
        Ok::<_, color_eyre::Report>(())
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(server, client)
    })
    .await??;
    Ok(())
}
