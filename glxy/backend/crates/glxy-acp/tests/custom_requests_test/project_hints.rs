use super::*;
use crate::common_tests::fixtures::PermissionDecision;
use glxy::conversation::message::Message;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolRequestParams;
use serde_json::Value;
use std::time::Duration;

struct PromptCaptureProvider {
    model: ModelConfig,
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
    connect: Arc<std::sync::OnceLock<Value>>,
}

#[async_trait::async_trait]
impl Provider for PromptCaptureProvider {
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
        system: &str,
        messages: &[Message],
        tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        if !tools.is_empty() {
            self.prompts.lock().unwrap().push(system.to_owned());
        }
        let replies: Vec<_> = messages
            .iter()
            .flat_map(|message| &message.content)
            .filter_map(|content| content.as_tool_response_text())
            .collect();
        let message = if tools.is_empty() {
            Message::assistant().with_text("Hint capture session")
        } else if replies.is_empty() {
            match self.connect.get() {
                Some(connect) => Message::assistant().with_tool_request(
                    "attach-project-hints",
                    Ok(CallToolRequestParams::new("connect_executor")
                        .with_arguments(connect.as_object().unwrap().clone())),
                ),
                None => Message::assistant().with_text("done"),
            }
        } else {
            assert_eq!(replies.len(), 1, "{replies:?}");
            let response: Value =
                serde_json::from_str(&replies[0]).expect("connect_executor JSON response");
            assert!(response["executor"].is_string(), "{response}");
            Message::assistant().with_text("done")
        };
        Ok(Box::pin(futures::stream::iter([Ok((Some(message), None))])))
    }
}

#[test]
fn executor_attach_injects_project_hints_mid_turn() {
    run_test(async {
        const HINT: &str = "project guidance supplied by the executor";

        let project = tempfile::tempdir().unwrap();
        let root = project.path().to_owned();
        std::fs::write(root.join("AGENTS.md"), HINT).unwrap();
        let host_root = tempfile::tempdir().unwrap();
        let socket = root.join("executor.sock");
        let uri = format!("unix://{}", socket.display());
        let host_uri = uri.clone();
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

        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = prompts.clone();
        let connect = Arc::new(std::sync::OnceLock::new());
        let provider_connect = connect.clone();
        let factory: AcpProviderFactory = Arc::new(move |_, model, _| {
            let prompts = captured.clone();
            let connect = provider_connect.clone();
            Box::pin(async move {
                Ok(Arc::new(PromptCaptureProvider {
                    model,
                    prompts,
                    connect,
                }) as Arc<dyn Provider>)
            })
        });
        let data_root = tempfile::tempdir().unwrap();
        let config = TestConnectionConfig {
            cwd: Some(project),
            data_root: data_root.path().to_owned(),
            provider_factory: Some(factory),
            ..Default::default()
        };
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(config, openai).await;
        let SessionData { mut session, .. } = conn.new_session().await.unwrap();

        session
            .prompt("before attach", PermissionDecision::AllowOnce)
            .await
            .unwrap();
        {
            let prompts = prompts.lock().unwrap();
            assert_eq!(prompts.len(), 1);
            assert!(!prompts[0].contains(HINT), "{}", prompts[0]);
        }

        let host = attach_host(&conn, &session.session_id().0, &host_uri, host_root.path()).await;
        connect
            .set(serde_json::json!({
                "name": "guest",
                "uri": host_uri,
                "root": root,
                "via": host,
            }))
            .unwrap();
        session
            .prompt("attach during this turn", PermissionDecision::AllowOnce)
            .await
            .unwrap();

        let prompts = prompts.lock().unwrap();
        assert_eq!(prompts.len(), 3);
        for prompt in &prompts[..2] {
            assert!(!prompt.contains(HINT), "{prompt}");
        }
        assert!(prompts[2].contains(HINT), "{}", prompts[2]);
        drop(prompts);
        server.abort();
    });
}
