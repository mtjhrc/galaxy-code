use super::*;
use common_tests::fixtures::PermissionDecision;
use glxy::conversation::message::Message;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolRequestParams;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;

const ECHO: &str = "mcp_demo__echo";
const COMMAND: [&str; 2] = ["python3", "echo_mcp.py"];

struct McpProvider {
    model: ModelConfig,
    connect: Value,
}

#[async_trait::async_trait]
impl Provider for McpProvider {
    fn get_name(&self) -> &str {
        "openai"
    }

    fn get_model_config(&self) -> ModelConfig {
        self.model.clone()
    }

    async fn fetch_recommended_models(&self) -> Result<Vec<String>, ProviderError> {
        Ok(vec![self.model.model_name.clone()])
    }

    async fn stream(
        &self,
        _model: &ModelConfig,
        _session: &str,
        _system: &str,
        messages: &[Message],
        tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        // Auxiliary inferences, e.g. session title generation, have no tools.
        if tools.is_empty() {
            return Ok(Box::pin(futures::stream::iter([Ok((
                Some(Message::assistant().with_text("Echo session")),
                None,
            ))])));
        }
        let replies: Vec<_> = messages
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|c| c.as_tool_response_text())
            .collect();
        let executor = |i: usize| {
            let result: Value = serde_json::from_str(&replies[i]).expect("connect_executor result");
            result["executor"].as_str().unwrap().to_owned()
        };
        let available = |name: &str| {
            tools
                .iter()
                .any(|t| t.name == format!("executor-tools__{name}"))
        };
        let call = |name: &str, args: Value| {
            assert!(available(name), "missing {name} after {replies:?}");
            Message::assistant().with_tool_request(
                format!("step{}", replies.len()),
                Ok(
                    CallToolRequestParams::new(format!("executor-tools__{name}"))
                        .with_arguments(args.as_object().unwrap().clone()),
                ),
            )
        };

        // One prompt exercises tool publication and both removal paths in
        // the model loop. Leave a fresh live executor for the ACP requests.
        let message = match replies.len() {
            0 => call("connect_executor", self.connect.clone()),
            1 | 5 => {
                assert!(!available(ECHO), "{replies:?}");
                call(
                    "connect_mcp",
                    json!({
                        "executor":executor(0), "name":"demo", "transport":"stdio", "command":COMMAND
                    }),
                )
            }
            2 => call(ECHO, json!({"text":"from a model"})),
            3 => {
                assert_eq!(replies[2], "echo: from a model");
                call("list_mcp", json!({}))
            }
            4 => {
                let attached: Value = serde_json::from_str(&replies[1]).unwrap();
                let inventory: Value = serde_json::from_str(&replies[3]).unwrap();
                assert_eq!(
                    inventory,
                    json!({
                        "executors":[{"executor":executor(0), "name":"guest"}],
                        "attachments":[attached],
                    })
                );
                call("disconnect_mcp", json!({"name":"demo"}))
            }
            6 => {
                assert!(available(ECHO), "{replies:?}");
                call("disconnect_executor", json!({"executor":executor(0)}))
            }
            7 => {
                assert!(!available(ECHO), "{replies:?}");
                call("connect_executor", self.connect.clone())
            }
            8 => {
                assert!(!available(ECHO), "{replies:?}");
                assert_ne!(executor(0), executor(7));
                Message::assistant().with_text(executor(7))
            }
            _ => panic!("unexpected replies: {replies:?}"),
        };
        Ok(Box::pin(futures::stream::iter([Ok((Some(message), None))])))
    }
}

#[test]
fn dynamic_mcp_model_and_acp_lifecycle() {
    run_test(async {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Only the executor's working directory contains the relative script.
        std::fs::write(
            root.join(COMMAND[1]),
            include_str!("../test_data/echo_mcp.py"),
        )
        .unwrap();
        let socket = root.join("executor.sock");
        let uri = format!("unix://{}", socket.display());
        let connect = json!({"name":"guest","uri":uri,"root":root,"via":"server"});
        let server =
            tokio::spawn(async move { galaxy_code_executor::run_main_with_listen_url(&uri).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !socket.exists() {
                assert!(!server.is_finished());
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let factory: AcpProviderFactory = Arc::new(move |_, model, _| {
            let connect = connect.clone();
            Box::pin(
                async move { Ok(Arc::new(McpProvider { model, connect }) as Arc<dyn Provider>) },
            )
        });
        let config = TestConnectionConfig {
            provider_factory: Some(factory),
            ..Default::default()
        };
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(config, openai).await;
        let SessionData { mut session, .. } = conn.new_session().await.unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(40),
            session.prompt("Exercise the echo tool", PermissionDecision::AllowOnce),
        )
        .await
        .unwrap()
        .unwrap();

        // Opening another thread on the same connection unloads the first.
        let other_openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut other_conn =
            AcpServerConnection::new(TestConnectionConfig::default(), other_openai).await;
        let other = other_conn.new_session().await.unwrap().session;
        let id = session.session_id().0.clone();
        let mcp = |action: Value| {
            send_custom(
                conn.cx(),
                "_glxy/mcp",
                json!({"sessionId":id, "action":action}),
            )
        };
        let tools = || send_custom(conn.cx(), "_goose/tools", json!({"sessionId":id}));
        let attach = |executor: &str| {
            json!({
                "op":"connect", "name":"demo", "executor":executor,
                "endpoint":{"transport":"stdio", "command":COMMAND}
            })
        };
        let list = || mcp(json!({"op":"list"}));
        let before = list().await.unwrap();
        let message = before["message"].as_str().unwrap();
        assert!(
            message.contains(&format!("guest ({})", result.text)),
            "{before}"
        );
        assert!(!message.contains("demo"), "{before}");
        assert!(mcp(attach("server")).await.is_err());
        let host = send_custom(
            conn.cx(),
            "_goose/extensions/add",
            json!({"sessionId":id,"config":{"type":"stdio","name":"demo","cmd":"echo","args":[]}}),
        )
        .await;
        assert!(host.unwrap_err().to_string().contains("static"));
        assert!(!tools().await.unwrap().to_string().contains(ECHO));

        mcp(attach(&result.text)).await.unwrap();
        let connected = list().await.unwrap();
        assert!(
            connected["message"].as_str().unwrap().contains("demo"),
            "{connected}"
        );
        assert!(tools()
            .await
            .unwrap()
            .to_string()
            .contains("executor-tools__mcp_demo__echo"));
        let other_tools = send_custom(
            other_conn.cx(),
            "_goose/tools",
            json!({
                "sessionId":other.session_id().0,
            }),
        )
        .await
        .unwrap();
        assert!(!other_tools.to_string().contains(ECHO));
        let foreign = send_custom(
            other_conn.cx(),
            "_glxy/mcp",
            json!({
                "sessionId":other.session_id().0, "action":attach(&result.text)
            }),
        )
        .await;
        assert!(foreign.is_err(), "{foreign:?}");
        mcp(json!({"op":"disconnect", "name":"demo"}))
            .await
            .unwrap();
        assert_eq!(list().await.unwrap(), before);
        assert!(!tools().await.unwrap().to_string().contains(ECHO));
        server.abort();
    });
}
