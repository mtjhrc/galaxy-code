use super::*;
use crate::common_tests::fixtures::PermissionDecision;
use glxy::conversation::message::Message;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolRequestParams;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;

// The executor symlinks the current executable as $EDITOR. Dispatch that
// invocation before libtest parses the editor's filename as a test filter.
#[ctor::ctor]
fn dispatch_editor() {
    if let Some(result) = galaxy_code_executor::run_editor_if_requested() {
        result.expect("run editor helper");
        std::process::exit(0);
    }
}

struct EditorProvider {
    model: ModelConfig,
    connect: Value,
}

#[async_trait::async_trait]
impl Provider for EditorProvider {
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
        // Tool-call title summarization uses the same provider with no tools.
        if tools.is_empty() {
            let message = Message::assistant().with_text("tool summary");
            return Ok(Box::pin(futures::stream::iter([Ok((Some(message), None))])));
        }
        let replies: Vec<_> = messages
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|c| c.as_tool_response_text())
            .collect();
        let reply = |i: usize| serde_json::from_str::<Value>(&replies[i]).expect("tool JSON");
        let available = |name: &str| tools.iter().any(|t| t.name == name.to_string());
        let call = |name: &str, args: Value| {
            assert!(available(name), "missing {name} after {replies:?}");
            Message::assistant().with_tool_request(
                format!("step{}", replies.len()),
                Ok(CallToolRequestParams::new(name.to_string())
                    .with_arguments(args.as_object().unwrap().clone())),
            )
        };
        let message = match replies.len() {
            0 => call("connect_executor", self.connect.clone()),
            1 => {
                assert!(!available("close_editor"));
                call(
                    "shell",
                    json!({"executor":reply(0)["executor"],"command":"\"$EDITOR\" message && cat message","timeout_secs":20}),
                )
            }
            n => {
                let executor = reply(0)["executor"].clone();
                let path = reply(1)["path"].as_str().unwrap().to_owned();
                assert!(path.starts_with("editor://"));
                match n {
                    2 => {
                        assert!(available("close_editor"));
                        call("read", json!({"executor":executor,"path":path}))
                    }
                    3 => {
                        assert_eq!(replies[2], "old\n");
                        call(
                            "apply_patch",
                            json!({"executor":executor,"patch":format!("*** Begin Patch\n*** Update File: {path}\n@@\n-old\n+new\n*** End Patch")}),
                        )
                    }
                    4 => call(
                        "close_editor",
                        json!({"executor":executor,"path":path,"action":"save"}),
                    ),
                    _ => {
                        let status = reply(n - 1);
                        if status["state"] == "running" && n < 10 {
                            call(
                                "process_read",
                                json!({"executor":executor,"process":status["process"]}),
                            )
                        } else {
                            assert_eq!(status["exit_code"], 0);
                            assert!(!available("close_editor"));
                            Message::assistant().with_text("Saved")
                        }
                    }
                }
            }
        };
        Ok(Box::pin(futures::stream::iter([Ok((Some(message), None))])))
    }
}

#[test]
fn patch_and_save_editor_via_model_tools() {
    run_test(async {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("message"), "old\n").unwrap();
        let socket = root.join("executor.sock");
        let uri = format!("unix://{}", socket.display());
        let server_uri = uri.clone();
        let server = tokio::spawn(async move {
            galaxy_code_executor::run_main_with_listen_url(&server_uri).await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !socket.exists() {
                assert!(!server.is_finished());
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let connect = json!({"name":"editor","uri":uri,"root":root,"via":"server"});
        let factory: AcpProviderFactory = Arc::new(move |_, model, _| {
            let connect = connect.clone();
            Box::pin(
                async move { Ok(Arc::new(EditorProvider { model, connect }) as Arc<dyn Provider>) },
            )
        });
        let config = TestConnectionConfig {
            provider_factory: Some(factory),
            data_root: root.into(),
            ..Default::default()
        };
        std::fs::write(
            root.join(glxy::config::base::BACKEND_CONFIG_FILE),
            format!("model = '{}'\nprovider = 'openai'\n", config.current_model),
        )
        .unwrap();
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(config, openai).await;
        let SessionData { mut session, .. } = conn.new_session().await.unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(40),
            session.prompt("Edit message", PermissionDecision::AllowOnce),
        )
        .await
        .unwrap()
        .unwrap();
        server.abort();
        assert_eq!(result.text, "Saved");
        assert_eq!(
            std::fs::read_to_string(root.join("message")).unwrap(),
            "new\n"
        );
    });
}
