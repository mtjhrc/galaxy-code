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

// Code mode launches this test executable as a Monty subprocess.
#[cfg(unix)]
#[ctor::ctor]
fn dispatch_code_worker() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(glxy::agents::WORKER_ARG))
    {
        glxy::agents::run_worker().unwrap();
        std::process::exit(0);
    }
}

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

fn tool_names(response: &serde_json::Value) -> Vec<&str> {
    response["tools"]
        .as_array()
        .expect("missing tools array")
        .iter()
        .map(|tool| tool["name"].as_str().expect("missing tool name"))
        .collect()
}

#[test]
fn test_list_tools() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        let SessionData { session, .. } = conn.new_session().await.unwrap();
        let session_id = session.session_id().0.clone();

        let result = send_custom(
            conn.cx(),
            "_glxy/tools",
            serde_json::json!({ "sessionId": session_id }),
        )
        .await;
        assert!(result.is_ok(), "expected ok, got: {:?}", result);

        let response = result.unwrap();
        let tools = response["tools"].as_array().expect("missing tools array");
        let names = tool_names(&response);
        assert!(names.contains(&"code"));
        assert!(!names.contains(&"search_tools") && !names.contains(&"call_tool"));
        for tool in tools {
            assert!(tool
                .get("_meta")
                .and_then(|meta| meta.get("glxy_extension"))
                .is_none());
        }
        assert!(!response.to_string().contains("executor-tools"));
    });
}

#[test]
fn test_custom_list_providers() {
    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        let response = send_custom(conn.cx(), "_glxy/providers/list", serde_json::json!({}))
            .await
            .expect("provider list should succeed");
        let providers = response
            .get("providers")
            .and_then(|value| value.as_array())
            .expect("missing providers array");

        assert!(
            providers.iter().any(|provider| {
                provider.get("id") == Some(&serde_json::json!("glxy"))
                    && provider.get("label") == Some(&serde_json::json!("Galaxy Code (Default)"))
            }),
            "expected Galaxy Code default provider sentinel"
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
    use pretty_assertions::assert_eq;

    run_test(async {
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let conn = AcpServerConnection::new(TestConnectionConfig::default(), openai).await;

        send_custom(
            conn.cx(),
            "_glxy/config/upsert",
            serde_json::json!({
                "key": "provider",
                "value": "anthropic",
            }),
        )
        .await
        .expect("config upsert should succeed");

        let response = send_custom(
            conn.cx(),
            "_glxy/config/read",
            serde_json::json!({
                "key": "provider",
            }),
        )
        .await
        .expect("config read should succeed");
        assert_eq!(response.get("value"), Some(&serde_json::json!("anthropic")));

        send_custom(
            conn.cx(),
            "_glxy/config/remove",
            serde_json::json!({
                "key": "provider",
            }),
        )
        .await
        .expect("config remove should succeed");

        let response = send_custom(
            conn.cx(),
            "_glxy/config/read",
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
            "_glxy/session/provider/update",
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
            "_glxy/session/provider/update",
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

async fn attach_host(
    conn: &AcpServerConnection,
    id: &str,
    uri: &str,
    root: &std::path::Path,
) -> serde_json::Value {
    use serde_json::json;
    send_custom(
        conn.cx(),
        "_glxy/executor/connect",
        json!({
            "sessionId":id,"name":"host","uri":uri,"root":root,"mounts":[]
        }),
    )
    .await
    .unwrap();
    let listed = send_custom(conn.cx(), "_glxy/executor/list", json!({"sessionId":id}))
        .await
        .unwrap();
    listed["executors"][0]["executor"].clone()
}

#[test]
fn user_connection_preserves_executor_tools() {
    use serde_json::json;
    use std::time::Duration;

    run_test(async {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("executor.sock");
        let uri = format!("unix://{}", socket.display());
        let host_uri = uri.clone();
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
        let openai = OpenAiFixture::new(vec![], AcpServerConnection::expected_session_id()).await;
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
        let SessionData { session, .. } = conn.new_session().await.unwrap();
        let request = json!({"sessionId":session.session_id().0});
        let before = send_custom(conn.cx(), "_glxy/tools", request.clone())
            .await
            .unwrap();
        attach_host(&conn, &session.session_id().0, &host_uri, tmp.path()).await;
        let after = send_custom(conn.cx(), "_glxy/tools", request.clone())
            .await
            .unwrap();
        assert_eq!(before["tools"], after["tools"]);
        let after_names = tool_names(&after);
        assert!(after_names.contains(&"connect_executor"));
        assert!(after_names.contains(&"shell"), "{after}");
        assert!(after_names.contains(&"apply_patch"), "{after}");
        assert!(!after_names.contains(&"edit"), "{after}");
        conn.set_config_option(&session.session_id().0, "model", "o4-mini")
            .await
            .unwrap();
        let switched = send_custom(conn.cx(), "_glxy/tools", request)
            .await
            .unwrap();
        let switched_names = tool_names(&switched);
        assert!(switched_names.contains(&"edit"), "{switched}");
        assert!(!switched_names.contains(&"apply_patch"), "{switched}");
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

#[cfg(unix)]
#[path = "custom_requests_test/project_hints.rs"]
mod project_hints;

#[cfg(unix)]
#[path = "custom_requests_test/background.rs"]
mod background;
