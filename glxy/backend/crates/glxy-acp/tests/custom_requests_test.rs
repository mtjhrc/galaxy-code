use crate::common_tests::fixtures::run_test;
use crate::common_tests::fixtures::send_custom;
use crate::common_tests::fixtures::server::AcpServerConnection;
use crate::common_tests::fixtures::Connection;
use crate::common_tests::fixtures::Session;
use crate::common_tests::fixtures::SessionData;
use crate::common_tests::fixtures::TestConnectionConfig;
use glxy::model::ModelConfig;
use glxy::providers::base::MessageStream;
use glxy::providers::base::Provider;
use glxy::providers::errors::ProviderError;
use glxy_acp::server::AcpProviderFactory;
use glxy_test_support::EnforceSessionId;
use std::sync::Arc;

use crate::common_tests::fixtures::OpenAiFixture;

struct MockProvider {
    name: String,
    model_config: ModelConfig,
    recommended_models: Vec<String>,
}

#[async_trait::async_trait]
impl Provider for MockProvider {
    fn get_name(&self) -> &str {
        &self.name
    }

    async fn stream(
        &self,
        _model_config: &ModelConfig,
        _session_id: &str,
        _system: &str,
        _messages: &[glxy::conversation::message::Message],
        _tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        unimplemented!()
    }

    fn get_model_config(&self) -> ModelConfig {
        self.model_config.clone()
    }

    async fn fetch_supported_models(&self) -> Result<Vec<String>, ProviderError> {
        Ok(self.recommended_models.clone())
    }
}

fn mock_provider_factory() -> AcpProviderFactory {
    Arc::new(|provider_name, model_config, _extensions| {
        Box::pin(async move {
            let recommended_models = match provider_name.as_str() {
                "anthropic" => vec![
                    "claude-3-7-sonnet-latest".to_string(),
                    "claude-3-5-haiku-latest".to_string(),
                ],
                _ => vec!["gpt-4o".to_string(), "o4-mini".to_string()],
            };
            Ok(Arc::new(MockProvider {
                name: provider_name,
                model_config,
                recommended_models,
            }) as Arc<dyn Provider>)
        })
    })
}

#[test]
fn test_custom_get_tools() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        let SessionData { session, .. } = conn.new_session().await.unwrap();
        let session_id = session.session_id().0.clone();

        let result = send_custom(
            conn.cx(),
            "_goose/tools",
            serde_json::json!({ "sessionId": session_id }),
        )
        .await;
        assert!(result.is_ok(), "expected ok, got: {:?}", result);

        let response = result.unwrap();
        let tools = response.get("tools").expect("missing 'tools' field");
        assert!(tools.is_array(), "tools should be array");
    });
}

#[test]
fn test_custom_get_extensions() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        let result =
            send_custom(conn.cx(), "_goose/config/extensions", serde_json::json!({})).await;
        assert!(result.is_ok(), "expected ok, got: {:?}", result);

        let response = result.unwrap();
        assert!(
            response.get("extensions").is_some(),
            "missing 'extensions' field"
        );
        assert!(
            response.get("warnings").is_some(),
            "missing 'warnings' field"
        );
    });
}

#[test]
fn test_custom_list_providers() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        let response = send_custom(conn.cx(), "_goose/providers/list", serde_json::json!({}))
            .await
            .expect("provider list should succeed");
        let providers = response
            .get("providers")
            .and_then(|value| value.as_array())
            .expect("missing providers array");

        assert!(
            providers.iter().any(|provider| {
                provider.get("id") == Some(&serde_json::json!("glxy"))
                    && provider.get("label") == Some(&serde_json::json!("Goose (Default)"))
            }),
            "expected Goose default provider sentinel"
        );
        assert!(
            providers
                .iter()
                .any(|provider| provider.get("id") == Some(&serde_json::json!("openai"))),
            "expected at least one concrete provider from the glxy registry"
        );
    });
}

#[test]
fn test_custom_config_crud() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        send_custom(
            conn.cx(),
            "_goose/config/upsert",
            serde_json::json!({
                "key": "provider",
                "value": "anthropic",
            }),
        )
        .await
        .expect("config upsert should succeed");

        let response = send_custom(
            conn.cx(),
            "_goose/config/read",
            serde_json::json!({
                "key": "provider",
            }),
        )
        .await
        .expect("config read should succeed");
        assert_eq!(response.get("value"), Some(&serde_json::json!("anthropic")));

        send_custom(
            conn.cx(),
            "_goose/config/remove",
            serde_json::json!({
                "key": "provider",
            }),
        )
        .await
        .expect("config remove should succeed");

        let response = send_custom(
            conn.cx(),
            "_goose/config/read",
            serde_json::json!({
                "key": "provider",
            }),
        )
        .await
        .expect("config read after remove should succeed");
        assert_eq!(response.get("value"), Some(&serde_json::Value::Null));
    });
}

#[test]
fn refresh_models_respects_provider_identity_and_reloads_aliases() {
    use pretty_assertions::assert_eq;
    use serde_json::json;
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(glxy::config::base::BACKEND_CONFIG_FILE);
        let write = |alias: &str| {
            std::fs::write(&path,format!(
            "provider = 'openai'\nmodel = 'team/shared'\n[providers.openai.models.'{alias}']\n[providers.other.models.private]\n"
        )).unwrap()
        };
        write("first");
        let config = TestConnectionConfig {
            provider_factory: Some(mock_provider_factory()),
            data_root: root.path().to_owned(),
            current_model: "team/shared".into(),
            ..Default::default()
        };
        let mut conn = AcpServerConnection::new(config, openai).await;
        let SessionData { session, .. } = conn.new_session().await.unwrap();
        // The first file is already in place. Avoid truncating it while
        // the new session is still reading its configuration.
        for alias in ["first", "second"] {
            if alias == "second" {
                write(alias);
            }
            let result = send_custom(
                conn.cx(),
                "_glxy/session/models",
                json!({"sessionId":session.session_id().0}),
            )
            .await
            .unwrap();
            assert_eq!(
                result,
                json!({"provider":"openai","current":"team/shared","models":[alias,"team/shared","gpt-4o","o4-mini"]})
            );
        }
    });
}

#[test]
fn test_provider_switching_updates_session_state() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let config = TestConnectionConfig {
            provider_factory: Some(mock_provider_factory()),
            current_model: "gpt-4o".to_string(),
            ..Default::default()
        };
        let mut conn = AcpServerConnection::new(config, openai).await;

        let SessionData { session, .. } = conn.new_session().await.unwrap();
        let session_id = session.session_id().0.clone();

        conn.set_config_option(&session_id, "provider", "anthropic")
            .await
            .expect("provider config option should succeed");

        let response = send_custom(
            conn.cx(),
            "_goose/session/provider/update",
            serde_json::json!({
                "sessionId": session_id,
                "provider": "openai",
                "model": "o4-mini",
            }),
        )
        .await
        .expect("provider update should succeed");
        let config_options = response
            .get("configOptions")
            .and_then(|value| value.as_array())
            .expect("missing config options");
        assert!(
            !config_options.is_empty(),
            "expected refreshed config options"
        );

        let response = send_custom(
            conn.cx(),
            "_goose/session/provider/update",
            serde_json::json!({
                "sessionId": session_id,
                "provider": "glxy",
            }),
        )
        .await
        .expect("provider reset to glxy should succeed");
        let config_options = response
            .get("configOptions")
            .and_then(|value| value.as_array())
            .expect("missing config options after reset");
        assert!(
            config_options
                .iter()
                .any(|option| option.get("id") == Some(&serde_json::json!("provider"))),
            "missing provider config option after reset"
        );
    });
}

#[test]
fn test_custom_unknown_method() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        let result = send_custom(conn.cx(), "_unknown/method", serde_json::json!({})).await;
        assert!(result.is_err(), "expected method_not_found error");
    });
}

#[test]
fn connect_from_empty_session_refreshes_tools_in_the_same_reply() {
    use crate::common_tests::fixtures::PermissionDecision;
    use pretty_assertions::assert_eq;
    use serde_json::json;
    use std::time::Duration;

    run_test(async {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("executor.sock");
        let uri = format!("unix://{}", socket.display());
        let args = json!({"via":"server","name":"guest","uri":uri,"root":tmp.path()});
        let server =
            tokio::spawn(async move { galaxy_code_executor::run_main_with_listen_url(&uri).await });
        tokio::time::timeout(Duration::from_secs(3), async {
            while !socket.exists() {
                assert!(!server.is_finished());
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let chunk = json!({
            "id":"chatcmpl-connect","object":"chat.completion.chunk","created":1773623503,
            "model":glxy_test_support::TEST_MODEL,
            "choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{
                "index":0,"id":"call_connect","type":"function",
                "function":{"name":"executor-tools__connect_executor","arguments":args.to_string()}
            }]},"finish_reason":"tool_calls"}]
        });
        let response = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let openai = OpenAiFixture::new(
            vec![
                ("executor-tools__connect_executor".into(), response.leak()),
                (
                    "executor-tools__shell".into(),
                    include_str!("test_data/openai_tool_result.txt"),
                ),
            ],
            AcpServerConnection::expected_session_id(),
        )
        .await;
        let data_root = tmp.path().join("config");
        std::fs::create_dir(&data_root).unwrap();
        let model = glxy_test_support::TEST_MODEL;
        std::fs::write(data_root.join(glxy::config::base::BACKEND_CONFIG_FILE),
            format!("model = '{model}'\nprovider = 'openai'\n[providers.openai.tools]\napply_patch = false\n[models.'{model}'.tools]\nedit = false\n[providers.openai.models.'{model}'.tools]\napply_patch = true\n")).unwrap();
        let config = TestConnectionConfig {
            data_root,
            ..Default::default()
        };
        let mut conn = AcpServerConnection::new(config, openai).await;
        let SessionData { mut session, .. } = conn.new_session().await.unwrap();
        let request = json!({"sessionId":session.session_id().0});
        let before = send_custom(conn.cx(), "_goose/tools", request.clone())
            .await
            .unwrap();
        assert!(!before.to_string().contains("executor-tools__shell"));
        let output = session
            .prompt("Connect the guest.", PermissionDecision::AllowOnce)
            .await
            .unwrap();
        assert_eq!(output.text, glxy_test_support::FAKE_CODE);
        let after = send_custom(conn.cx(), "_goose/tools", request.clone())
            .await
            .unwrap();
        assert!(after.to_string().contains("executor-tools__shell"));
        assert!(
            after.to_string().contains("executor-tools__apply_patch"),
            "{after}"
        );
        assert!(!after.to_string().contains("executor-tools__edit"));
        conn.set_config_option(&session.session_id().0, "model", "o4-mini")
            .await
            .unwrap();
        let switched = send_custom(conn.cx(), "_goose/tools", request)
            .await
            .unwrap();
        assert!(
            switched.to_string().contains("executor-tools__edit"),
            "{switched}"
        );
        assert!(!switched.to_string().contains("executor-tools__apply_patch"));
        server.abort();
    });
}

#[cfg(unix)]
#[path = "custom_requests_test/editor.rs"]
mod editor;

#[cfg(unix)]
#[path = "custom_requests_test/dynamic_mcp.rs"]
mod dynamic_mcp;

#[cfg(unix)]
#[path = "custom_requests_test/executor_permissions.rs"]
mod executor_permissions;

#[cfg(unix)]
#[path = "custom_requests_test/file_tools.rs"]
mod file_tools;
