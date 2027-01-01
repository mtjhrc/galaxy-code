//! Exercise the real permission request path with two simultaneous routes.
use super::*;
use crate::common_tests::fixtures::PermissionDecision;
use glxy::conversation::message::Message;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolRequestParams;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;

struct PolicyProvider {
    config: ModelConfig,
    guest: Value,
}

#[async_trait::async_trait]
impl Provider for PolicyProvider {
    fn get_name(&self) -> &str {
        "openai"
    }
    fn get_model_config(&self) -> ModelConfig {
        self.config.clone()
    }
    async fn fetch_recommended_models(&self) -> Result<Vec<String>, ProviderError> {
        Ok(vec![self.config.model_name.clone()])
    }
    async fn stream(
        &self,
        _model: &ModelConfig,
        _session: &str,
        _system: &str,
        messages: &[Message],
        tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        let replies: Vec<_> = messages
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|c| c.as_tool_response_text())
            .collect();
        let call = |name: &str, args: Value| {
            Message::assistant().with_tool_request(
                format!("p{}", replies.len()),
                Ok(CallToolRequestParams::new(name.to_string())
                    .with_arguments(args.as_object().unwrap().clone())),
            )
        };
        let message = if tools.is_empty() {
            Message::assistant().with_text("Permissions")
        } else if replies.is_empty() {
            let mut forbidden = self.guest.clone();
            forbidden["via"] = json!("server");
            call("connect_executor", forbidden)
        } else if replies.len() == 1 {
            assert!(
                replies[0].contains("unknown executor route server"),
                "{replies:?}"
            );
            call("list_executors", json!({}))
        } else if replies.len() == 2 {
            let mut guest = self.guest.clone();
            guest["via"] =
                serde_json::from_str::<Value>(&replies[1]).unwrap()[0]["executor"].clone();
            call("connect_executor", guest)
        } else {
            let ids = [
                serde_json::from_str::<Value>(&replies[1]).unwrap()[0]["executor"].clone(),
                serde_json::from_str::<Value>(&replies[2]).unwrap()["executor"].clone(),
            ];
            let last = messages.last().unwrap().as_concat_text();
            match last.as_str() {
                "write both" => call(
                    "write",
                    json!({"executor":ids[0],"path":"proof","content":"sensitive"}),
                ),
                "write again" => call(
                    "write",
                    json!({"executor":ids[1],"path":"second","content":"disallowed"}),
                ),
                _ if replies.len() == 4 => call(
                    "write",
                    json!({"executor":ids[1],"path":"proof","content":"sandbox"}),
                ),
                _ => Message::assistant().with_text("done"),
            }
        };
        Ok(Box::pin(futures::stream::iter([Ok((Some(message), None))])))
    }
}

#[test]
fn executor_grants_are_isolated_and_revocable() {
    run_test(async {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let uri = format!("unix://{}", socket.display());
        let host_uri = uri.clone();
        let host = dir.path().join("host");
        let root = dir.path().join("guest");
        std::fs::create_dir(&host).unwrap();
        std::fs::create_dir(&root).unwrap();
        let guest = json!({"name":"guest","root":root,"uri":uri});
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
        let factory: AcpProviderFactory = Arc::new(move |_, config, _| {
            let guest = guest.clone();
            Box::pin(
                async move { Ok(Arc::new(PolicyProvider { config, guest }) as Arc<dyn Provider>) },
            )
        });
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(
            TestConnectionConfig {
                provider_factory: Some(factory),
                ..Default::default()
            },
            openai,
        )
        .await;
        let SessionData { mut session, .. } = conn.new_session().await.unwrap();
        attach_host(&conn, &session.session_id().0, &host_uri, &host).await;
        let id = session.session_id().0.clone();
        let permissions = |change: Value| {
            send_custom(
                conn.cx(),
                "_glxy/executor/permissions",
                json!({"sessionId":id,"change":change}),
            )
        };
        session
            .prompt("attach guest", PermissionDecision::AllowOnce)
            .await
            .unwrap();
        let before = permissions(Value::Null).await.unwrap();
        let targets = before["executors"].as_array().unwrap();
        assert_eq!(targets.len(), 2);
        assert!(targets.iter().all(|t| t["permission"] == "ask"));
        let guest = &targets[1]["executor"];
        assert!(
            permissions(json!({"executor":"guest","permission":"allow"}))
                .await
                .is_err()
        );
        let allowed = permissions(json!({"executor":guest,"permission":"allow"}))
            .await
            .unwrap();
        assert_eq!(allowed["executors"][0], targets[0]);
        session
            .prompt("write both", PermissionDecision::RejectOnce)
            .await
            .unwrap();
        assert!(!dir.path().join("host/proof").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("guest/proof")).unwrap(),
            "sandbox"
        );
        assert_eq!(
            permissions(json!({"executor":guest,"permission":"ask"}))
                .await
                .unwrap(),
            before
        );
        session
            .prompt("write again", PermissionDecision::RejectOnce)
            .await
            .unwrap();
        assert!(!dir.path().join("guest/second").exists());
        server.abort();
    });
}
