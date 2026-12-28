// Required when compiled as standalone test "common"; harmless warning when included as module.
#![recursion_limit = "256"]
#![allow(unused_attributes)]

#[path = "../fixtures/mod.rs"]
pub mod fixtures;
use agent_client_protocol::v1::schema::ListSessionsResponse;
use agent_client_protocol::v1::schema::McpServer;
use agent_client_protocol::v1::schema::McpServerHttp;
use agent_client_protocol::v1::schema::SessionConfigSelectOptions;
use agent_client_protocol::v1::schema::SessionConfigValueId;
use agent_client_protocol::v1::schema::SessionInfo;
use agent_client_protocol::v1::schema::ToolCallStatus;
use fixtures::assert_notifications;
use fixtures::Connection;
use fixtures::FsFixture;
use fixtures::Notification;
use fixtures::OpenAiFixture;
use fixtures::PermissionDecision;
use fixtures::Session;
use fixtures::SessionData;
use fixtures::TerminalFixture;
use fixtures::TestConnectionConfig;
use fs_err as fs;
use glxy::config::base::BACKEND_CONFIG_FILE;
use glxy::config::permission::PermissionLevel;
use glxy::config::permission::PermissionManager;
use glxy::session::SessionManager;
use glxy::session::ThreadManager;
use glxy_acp::server::AcpProviderFactory;
use glxy_test_support::McpFixture;
use glxy_test_support::FAKE_CODE;
use glxy_test_support::TEST_IMAGE_B64;
use glxy_test_support::TEST_MODEL;
use pretty_assertions::assert_eq;
use sqlx::sqlite::SqlitePoolOptions;
use std::sync::Arc;

const SHELL_TEST_CONTENT: &str = "test-shell-content-98765";

struct BasicSession<C: Connection> {
    conn: C,
    session: C::Session,
}

async fn new_basic_session<C: Connection>(config: TestConnectionConfig) -> BasicSession<C> {
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(
        vec![(
            r#"</info-msg>\nwhat is 1+1""#.into(),
            include_str!("../test_data/openai_basic.txt"),
        )],
        expected_session_id.clone(),
    )
    .await;

    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt("what is 1+1", PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.text, "2");

    BasicSession { conn, session }
}

pub async fn run_list_sessions<C: Connection>() {
    let BasicSession { conn, session } =
        new_basic_session::<C>(TestConnectionConfig::default()).await;
    let response = conn.list_sessions().await.unwrap();
    let sessions = SessionManager::new(conn.data_root());
    let thread = ThreadManager::new(Arc::clone(sessions.storage()))
        .get_thread(&session.session_id().0)
        .await
        .unwrap();
    let mut expected_meta = serde_json::Map::new();
    expected_meta.insert(
        "createdAt".to_string(),
        serde_json::Value::String(thread.created_at.to_rfc3339()),
    );
    expected_meta.insert(
        "messageCount".to_string(),
        serde_json::Value::Number(2.into()),
    );
    assert_eq!(
        response,
        ListSessionsResponse::new(vec![SessionInfo::new(
            session.session_id().clone(),
            session.work_dir()
        )
        .title("New Chat".to_string())
        .updated_at(thread.updated_at.to_rfc3339())
        .meta(expected_meta)])
    );
}

pub async fn run_close_session<C: Connection>() {
    let BasicSession { conn, session } =
        new_basic_session::<C>(TestConnectionConfig::default()).await;
    let sid = &session.session_id().0;
    let data_root = conn.data_root();

    conn.close_session(sid).await.unwrap();

    // Provider close drops the connection, so verify via DB not list_sessions.
    let db_path = data_root.join("sessions").join("sessions.db");
    let pool = SqlitePoolOptions::new()
        .connect(&format!("sqlite:{}?mode=ro", db_path.display()))
        .await
        .unwrap();
    let db_ids: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(db_ids.len(), 1);

    let expected_session_id = C::expected_session_id();
    expected_session_id.set(sid);
    expected_session_id.assert_matches(&db_ids[0]);
}

pub async fn run_delete_session<C: Connection>() {
    let BasicSession { mut conn, session } =
        new_basic_session::<C>(TestConnectionConfig::default()).await;
    let sid = session.session_id().0.to_string();

    let before: Vec<_> = conn
        .list_sessions()
        .await
        .unwrap()
        .sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    assert!(before.contains(session.session_id()));

    conn.delete_session(&sid).await.unwrap();

    let after: Vec<_> = conn
        .list_sessions()
        .await
        .unwrap()
        .sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    assert!(!after.contains(session.session_id()));

    let err = conn.load_session(&sid, vec![]).await.unwrap_err();
    let acp_err = err.downcast::<agent_client_protocol::Error>().unwrap();
    assert_eq!(
        acp_err.code,
        agent_client_protocol::ErrorCode::RESOURCE_NOT_FOUND
    );
}

pub async fn run_config_mcp<C: Connection>() {
    let temp_dir = tempfile::tempdir().unwrap();
    let expected_session_id = C::expected_session_id();
    let prompt = "Use the get_code tool and output only its result.";
    let mcp = McpFixture::new(expected_session_id.clone()).await;

    let config_toml = format!(
        "GLXY_MODEL = '{TEST_MODEL}'\nGLXY_PROVIDER = 'openai'\n[extensions.mcp-fixture]\nenabled = true\ntype = 'streamable_http'\nname = 'mcp-fixture'\ndescription = 'MCP fixture'\nuri = \"{}\"\n",
        mcp.url
    );
    fs::write(temp_dir.path().join(BACKEND_CONFIG_FILE), config_toml).unwrap();

    // The test client cancels unexpected prompts. Only the configured tool
    // should run without another approval.
    PermissionManager::new(temp_dir.path().to_path_buf())
        .update_user_permission("mcp-fixture__get_code", PermissionLevel::AlwaysAllow);

    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.to_string(),
                include_str!("../test_data/openai_tool_call.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("../test_data/openai_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        data_root: temp_dir.path().to_path_buf(),
        ..Default::default()
    };

    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt(prompt, PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.text, FAKE_CODE);
    assert_notifications(
        &session.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Completed),
            Notification::AgentMessage,
        ],
    );
    expected_session_id.assert_matches(&session.session_id().0);
}

// Also proves developer loaded from backend_config.toml (not CLI args) gets ACP fs delegation.
pub async fn run_fs_read_text_file_true<C: Connection>() {
    // ACP fs-read routing has been removed; the session server no longer provides a
    // standalone `read` tool. ToolRouter (sub-task 5) will re-introduce it.
    // This test verifies that the ACP read_text_file handler is NOT invoked.
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(vec![], expected_session_id.clone()).await;
    let fs = FsFixture::new();
    let config = TestConnectionConfig {
        read_text_file: Some(fs.read_handler("/tmp/test_acp_read.txt", "test-read-content-12345")),
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    // Just verify a session can be created; the ACP handler is never invoked.
    let _session_data = conn.new_session().await.unwrap();
    fs.assert_not_called();
}

pub async fn run_fs_write_text_file_false<C: Connection>() {
    let _ = fs::remove_file("/tmp/test_acp_write.txt");

    let expected_session_id = C::expected_session_id();
    let prompt =
        "Use the write tool to write 'test-write-content-67890' to /tmp/test_acp_write.txt";
    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.to_string(),
                include_str!("../test_data/openai_fs_write_tool_call.txt"),
            ),
            (
                r#"Created /tmp/test_acp_write.txt"#.into(),
                include_str!("../test_data/openai_fs_write_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        builtins: vec!["developer".to_string()],
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt(prompt, PermissionDecision::AllowOnce)
        .await
        .unwrap();
    assert!(!output.text.is_empty());
    assert_eq!(
        fs::read_to_string("/tmp/test_acp_write.txt").unwrap(),
        "test-write-content-67890"
    );
    assert_notifications(
        &session.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Completed),
            Notification::AgentMessage,
        ],
    );
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_fs_write_text_file_true<C: Connection>() {
    // ACP fs-write routing has been removed; writes now go directly to the local filesystem
    // via DeveloperClient, identical to the _false variant.
    let _ = fs::remove_file("/tmp/test_acp_write.txt");

    let expected_session_id = C::expected_session_id();
    let prompt =
        "Use the write tool to write 'test-write-content-67890' to /tmp/test_acp_write.txt";
    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.to_string(),
                include_str!("../test_data/openai_fs_write_tool_call.txt"),
            ),
            (
                r#"Created /tmp/test_acp_write.txt"#.into(),
                include_str!("../test_data/openai_fs_write_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let fs = FsFixture::new();
    let config = TestConnectionConfig {
        builtins: vec!["developer".to_string()],
        write_text_file: Some(
            fs.write_handler("/tmp/test_acp_write.txt", "test-write-content-67890"),
        ),
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt(prompt, PermissionDecision::AllowOnce)
        .await
        .unwrap();
    assert!(!output.text.is_empty());
    assert_eq!(
        fs::read_to_string("/tmp/test_acp_write.txt").unwrap(),
        "test-write-content-67890"
    );
    assert_notifications(
        &session.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Completed),
            Notification::AgentMessage,
        ],
    );
    // ACP write handler is not called; write goes to local filesystem.
    fs.assert_not_called();
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_initialize_doesnt_hit_provider<C: Connection>() {
    let provider_factory: AcpProviderFactory =
        Arc::new(|_, _, _| Box::pin(async { Err(anyhow::anyhow!("no provider configured")) }));

    let openai = OpenAiFixture::new(vec![], C::expected_session_id()).await;
    let config = TestConnectionConfig {
        provider_factory: Some(provider_factory),
        ..Default::default()
    };

    let _conn = C::new(config, openai).await;
}

pub async fn run_load_permission_denied<C: Connection>() {
    let temp_dir = tempfile::tempdir().unwrap();
    let expected_session_id = C::expected_session_id();
    let prompt = "Use the get_code tool and output only its result.";
    let mcp = McpFixture::new(expected_session_id.clone()).await;

    let config_toml = format!(
        "GLXY_MODEL = '{TEST_MODEL}'\nGLXY_PROVIDER = 'openai'\n[extensions.mcp-fixture]\nenabled = true\ntype = 'streamable_http'\nname = 'mcp-fixture'\ndescription = 'MCP fixture'\nuri = \"{}\"\n",
        mcp.url
    );
    fs::write(temp_dir.path().join(BACKEND_CONFIG_FILE), config_toml).unwrap();

    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.to_string(),
                include_str!("../test_data/openai_tool_call.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("../test_data/openai_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        data_root: temp_dir.path().to_path_buf(),
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;

    let SessionData { session, .. } = conn.new_session().await.unwrap();
    let session_id = session.session_id().0.to_string();
    let SessionData {
        session: mut loaded,
        ..
    } = conn.load_session(&session_id, vec![]).await.unwrap();
    expected_session_id.set(&loaded.session_id().0);
    let output = loaded
        .prompt(prompt, PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.tool_status.unwrap(), ToolCallStatus::Failed);
    assert_notifications(
        &loaded.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Failed),
            Notification::AgentMessage,
        ],
    );
}

pub async fn run_load_model<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(
        vec![(
            r#""model":"o4-mini""#.into(),
            include_str!("../test_data/openai_basic.txt"),
        )],
        expected_session_id.clone(),
    )
    .await;

    let mut conn = C::new(TestConnectionConfig::default(), openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let session_id = session.session_id().0.to_string();
    conn.set_config_option(&session_id, "model", "o4-mini")
        .await
        .unwrap();

    let output = session
        .prompt("what is 1+1", PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.text, "2");

    let SessionData { models, .. } = conn.load_session(&session_id, vec![]).await.unwrap();
    assert_eq!(&*models.unwrap().current_value.0, "o4-mini");
}

pub async fn run_load_session_mcp<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let prompt = "Use the get_code tool and output only its result.";
    let mcp = McpFixture::new(expected_session_id.clone()).await;
    let mcp_url = mcp.url.clone();

    // Two rounds of tool call + tool result: one for new session, one for loaded session.
    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.to_string(),
                include_str!("../test_data/openai_tool_call.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("../test_data/openai_tool_result.txt"),
            ),
            (
                prompt.to_string(),
                include_str!("../test_data/openai_tool_call.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("../test_data/openai_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let mcp_servers = vec![McpServer::Http(McpServerHttp::new("mcp-fixture", &mcp_url))];

    let config = TestConnectionConfig {
        mcp_servers: mcp_servers.clone(),
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    // First prompt: tool should work in the new session.
    let output = session
        .prompt(prompt, PermissionDecision::AllowOnce)
        .await
        .unwrap();
    assert_eq!(output.text, FAKE_CODE, "tool call failed in new session");

    // Load the same session with MCP servers re-specified.
    let session_id = session.session_id().0.to_string();
    let SessionData {
        session: mut loaded_session,
        ..
    } = conn.load_session(&session_id, mcp_servers).await.unwrap();

    // Second prompt: tool should work in the loaded session.
    let output = loaded_session
        .prompt(prompt, PermissionDecision::AllowOnce)
        .await
        .unwrap();
    assert_eq!(output.text, FAKE_CODE, "tool call failed in loaded session");
}

pub async fn run_load_session_error<C: Connection>() {
    let openai = OpenAiFixture::new(vec![], C::expected_session_id()).await;
    let mut conn = C::new(TestConnectionConfig::default(), openai).await;

    let err = conn
        .load_session("nonexistent-session-id", vec![])
        .await
        .unwrap_err();

    let acp_err = err.downcast::<agent_client_protocol::Error>().unwrap();
    assert_eq!(
        acp_err,
        agent_client_protocol::Error::from(
            agent_client_protocol::v1::schema::Error::session_not_found("nonexistent-session-id")
        )
    );
}

pub async fn run_config_option_set_error<C: Connection>(
    config_id: &str,
    value: &str,
    session_id_override: Option<&str>,
    expected: agent_client_protocol::Error,
) {
    let openai = OpenAiFixture::new(vec![], C::expected_session_id()).await;
    let mut conn = C::new(TestConnectionConfig::default(), openai).await;
    let SessionData { session, .. } = conn.new_session().await.unwrap();

    let target_session_id = session_id_override
        .map(str::to_string)
        .unwrap_or_else(|| session.session_id().0.to_string());

    let err = conn
        .set_config_option(&target_session_id, config_id, value)
        .await
        .unwrap_err();

    let acp_err = err.downcast::<agent_client_protocol::Error>().unwrap();
    assert_eq!(acp_err, expected);
}

#[macro_export]
macro_rules! tests_config_option_set_error {
    ($conn:ty) => {
        #[test_case::test_case("model", "unused", Some("nonexistent-session-id"), agent_client_protocol::Error::from(agent_client_protocol::v1::schema::Error::session_not_found("nonexistent-session-id")) ; "session not found via config option")]
        #[test_case::test_case("thought_level", "high", None, agent_client_protocol::Error::invalid_params().data("Unsupported config option: thought_level") ; "unsupported config option")]
        fn test_config_option_set_error(
            config_id: &'static str,
            value: &'static str,
            session_id: Option<&'static str>,
            expected: agent_client_protocol::Error,
        ) {
            common_tests::fixtures::run_test(async move {
                common_tests::run_config_option_set_error::<$conn>(
                    config_id, value, session_id, expected,
                )
                .await
            });
        }
    };
}

fn assert_model_choices(options: &SessionConfigSelectOptions) {
    match options {
        SessionConfigSelectOptions::Ungrouped(options) => assert!(!options.is_empty()),
        SessionConfigSelectOptions::Grouped(groups) => {
            assert!(groups.iter().any(|group| !group.options.is_empty()));
        }
        other => panic!("unexpected model selector options {other:?}"),
    }
}

pub async fn run_model_list<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(vec![], expected_session_id.clone()).await;

    let mut conn = C::new(TestConnectionConfig::default(), openai).await;
    let SessionData { session, models } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let models = models.unwrap();
    assert_model_choices(&models.options);
    assert_eq!(models.current_value, SessionConfigValueId::new(TEST_MODEL));
}

#[allow(dead_code)]
pub async fn run_new_session_returns_initial_config<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(vec![], expected_session_id.clone()).await;

    let mut conn = C::new(TestConnectionConfig::default(), openai).await;
    let SessionData { session, models } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let models = models.expect("new_session should return models inline");
    assert_model_choices(&models.options);
}

pub async fn run_config_option_model_set<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(
        vec![
            // Prompt with switched model
            (
                r#""model":"o4-mini""#.into(),
                include_str!("../test_data/openai_basic.txt"),
            ),
            // Prompt with default model
            (
                format!(r#""model":"{TEST_MODEL}""#),
                include_str!("../test_data/openai_basic.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let mut conn = C::new(TestConnectionConfig::default(), openai).await;

    let SessionData {
        session: mut changed_session,
        ..
    } = conn.new_session().await.unwrap();
    let session_id = &changed_session.session_id().0;
    conn.set_config_option(session_id, "model", "o4-mini")
        .await
        .unwrap();
    assert_notifications(
        &changed_session.notifications(),
        &[Notification::ConfigOption],
    );

    expected_session_id.set(&changed_session.session_id().0);
    let output = changed_session
        .prompt("what is 1+1", PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.text, "2");

    assert_notifications(
        &changed_session.notifications(),
        &[Notification::AgentMessage],
    );

    // A new session must still use the default model.
    let SessionData {
        session: mut default_session,
        models,
    } = conn.new_session().await.unwrap();
    assert_eq!(
        models.unwrap().current_value,
        SessionConfigValueId::new(TEST_MODEL)
    );
    expected_session_id.set(&default_session.session_id().0);
    let output = default_session
        .prompt("what is 1+1", PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.text, "2");
    assert_notifications(
        &default_session.notifications(),
        &[Notification::AgentMessage],
    );

    let loaded = conn
        .load_session(&changed_session.session_id().0, vec![])
        .await
        .unwrap();
    assert_eq!(
        loaded.models.unwrap().current_value,
        SessionConfigValueId::new("o4-mini")
    );
}

pub async fn run_model_set_error_session_not_found<C: Connection>() {
    let openai = OpenAiFixture::new(vec![], C::expected_session_id()).await;
    let mut conn = C::new(TestConnectionConfig::default(), openai).await;
    let SessionData { .. } = conn.new_session().await.unwrap();

    let err = conn
        .set_config_option("nonexistent-session-id", "model", "o4-mini")
        .await
        .unwrap_err();

    let acp_err = err.downcast::<agent_client_protocol::Error>().unwrap();
    assert_eq!(
        acp_err,
        agent_client_protocol::Error::from(
            agent_client_protocol::v1::schema::Error::session_not_found("nonexistent-session-id")
        )
    );
}

pub async fn run_prompt_error<C: Connection>() {
    let BasicSession { conn, mut session } =
        new_basic_session::<C>(TestConnectionConfig::default()).await;
    let sid = session.session_id().0.to_string();

    conn.delete_session(&sid).await.unwrap();

    let err = session
        .prompt("test", PermissionDecision::Cancel)
        .await
        .unwrap_err();
    let acp_err = err.downcast::<agent_client_protocol::Error>().unwrap();
    assert_eq!(
        acp_err.code,
        agent_client_protocol::ErrorCode::RESOURCE_NOT_FOUND
    );
}

pub async fn run_permission_persistence<C: Connection>() {
    let cases = vec![
        (
            PermissionDecision::AllowAlways,
            ToolCallStatus::Completed,
            "[user]\nalways_allow = ['mcp-fixture__get_code']\nask_before = []\nnever_allow = []\n",
        ),
        (PermissionDecision::AllowOnce, ToolCallStatus::Completed, ""),
        (
            PermissionDecision::RejectAlways,
            ToolCallStatus::Failed,
            "[user]\nalways_allow = []\nask_before = []\nnever_allow = ['mcp-fixture__get_code']\n",
        ),
        (PermissionDecision::RejectOnce, ToolCallStatus::Failed, ""),
        (PermissionDecision::Cancel, ToolCallStatus::Failed, ""),
    ];

    let temp_dir = tempfile::tempdir().unwrap();
    let prompt = "Use the get_code tool and output only its result.";
    let expected_session_id = C::expected_session_id();
    let mcp = McpFixture::new(expected_session_id.clone()).await;
    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.to_string(),
                include_str!("../test_data/openai_tool_call.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("../test_data/openai_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        mcp_servers: vec![McpServer::Http(McpServerHttp::new("mcp-fixture", &mcp.url))],
        data_root: temp_dir.path().to_path_buf(),
        ..Default::default()
    };

    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let path = temp_dir.path().join(BACKEND_CONFIG_FILE);
    for (decision, expected_status, expected_toml) in cases {
        conn.reset_openai();
        conn.reset_permissions();
        let before = fs::read_to_string(&path)
            .unwrap()
            .parse::<toml::Table>()
            .unwrap();
        let output = session.prompt(prompt, decision).await.unwrap();

        assert_eq!(output.tool_status.unwrap(), expected_status);
        let actual = fs::read_to_string(&path)
            .unwrap()
            .parse::<toml::Table>()
            .unwrap();
        let mut expected = before;
        if !expected_toml.is_empty() {
            expected.insert(
                "permissions".into(),
                toml::Value::Table(expected_toml.parse().unwrap()),
            );
        }
        assert_eq!(actual, expected);
    }
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_prompt_basic<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(
        vec![(
            r#"</info-msg>\nwhat is 1+1""#.into(),
            include_str!("../test_data/openai_basic.txt"),
        )],
        expected_session_id.clone(),
    )
    .await;

    let mut conn = C::new(TestConnectionConfig::default(), openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt("what is 1+1", PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.text, "2");
    assert_notifications(&session.notifications(), &[Notification::AgentMessage]);
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_prompt_image<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let mcp = McpFixture::new(expected_session_id.clone()).await;
    let openai = OpenAiFixture::new(
        vec![
            (
                r#"</info-msg>\nUse the get_image tool and describe what you see in its result.""#
                    .into(),
                include_str!("../test_data/openai_image_tool_call.txt"),
            ),
            (
                r#""type":"image_url""#.into(),
                include_str!("../test_data/openai_image_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        mcp_servers: vec![McpServer::Http(McpServerHttp::new("mcp-fixture", &mcp.url))],
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt(
            "Use the get_image tool and describe what you see in its result.",
            PermissionDecision::AllowOnce,
        )
        .await
        .unwrap();
    assert_eq!(output.text, "Hello Goose!\nThis is a test image.");
    assert_notifications(
        &session.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Completed),
            Notification::AgentMessage,
        ],
    );
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_prompt_image_attachment<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(
        vec![(
            r#""type":"image_url""#.into(),
            include_str!("../test_data/openai_image_attachment.txt"),
        )],
        expected_session_id.clone(),
    )
    .await;

    let mut conn = C::new(TestConnectionConfig::default(), openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt_with_image(
            "Describe what you see in this image",
            TEST_IMAGE_B64,
            "image/png",
            PermissionDecision::Cancel,
        )
        .await
        .unwrap();
    assert!(output.text.contains("Hello Goose!"));
    assert_notifications(&session.notifications(), &[Notification::AgentMessage]);
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_prompt_mcp<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let mcp = McpFixture::new(expected_session_id.clone()).await;
    let openai = OpenAiFixture::new(
        vec![
            (
                r#"</info-msg>\nUse the get_code tool and output only its result.""#.into(),
                include_str!("../test_data/openai_tool_call.txt"),
            ),
            (
                format!(r#""content":"{FAKE_CODE}""#),
                include_str!("../test_data/openai_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        mcp_servers: vec![McpServer::Http(McpServerHttp::new("mcp-fixture", &mcp.url))],
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt(
            "Use the get_code tool and output only its result.",
            PermissionDecision::AllowOnce,
        )
        .await
        .unwrap();
    assert_eq!(output.text, FAKE_CODE);
    assert_notifications(
        &session.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Completed),
            Notification::AgentMessage,
        ],
    );
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_prompt_model_mismatch<C: Connection>() {
    // Start the connection where the current model is not desired.
    let config = TestConnectionConfig {
        current_model: "o4-mini".to_string(),
        ..Default::default()
    };

    // Server starts on o4-mini; client is configured with TEST_MODEL.
    // If session_model is seeded from the response, stream() detects the
    // mismatch and selects TEST_MODEL through the model config option before prompting.
    let BasicSession { conn: _, .. } = new_basic_session::<C>(config).await;
}

pub async fn run_prompt_skill<C: Connection>() {
    let cwd = tempfile::tempdir().unwrap();
    let skill_dir = cwd.path().join(".agents/skills/test-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: test-skill\ndescription: skill-loaded-in-acp-session\n---\nTest instructions\n",
    )
    .unwrap();

    let expected_session_id = C::expected_session_id();
    let openai = OpenAiFixture::new(
        vec![(
            "skill-loaded-in-acp-session".to_string(),
            include_str!("../test_data/openai_basic.txt"),
        )],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        builtins: vec!["summon".to_string()],
        cwd: Some(cwd),
        ..Default::default()
    };

    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt("what is 1+1", PermissionDecision::Cancel)
        .await
        .unwrap();
    assert_eq!(output.text, "2");
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_shell_terminal_false<C: Connection>() {
    let expected_session_id = C::expected_session_id();
    let prompt = format!("Run the command echo {SHELL_TEST_CONTENT} and output only its result.");
    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.clone(),
                include_str!("../test_data/openai_shell_tool_call.txt"),
            ),
            (
                SHELL_TEST_CONTENT.into(),
                include_str!("../test_data/openai_shell_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let config = TestConnectionConfig {
        builtins: vec!["developer".to_string()],
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt(&prompt, PermissionDecision::AllowOnce)
        .await
        .unwrap();
    assert!(!output.text.is_empty());
    assert_notifications(
        &session.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Completed),
            Notification::AgentMessage,
        ],
    );
    expected_session_id.assert_matches(&session.session_id().0);
}

pub async fn run_shell_terminal_true<C: Connection>() {
    // ACP terminal routing has been removed; shell now runs locally via DeveloperClient,
    // identical to the _false variant.
    let expected_session_id = C::expected_session_id();
    let prompt = format!("Run the command echo {SHELL_TEST_CONTENT} and output only its result.");
    let openai = OpenAiFixture::new(
        vec![
            (
                prompt.clone(),
                include_str!("../test_data/openai_shell_tool_call.txt"),
            ),
            (
                SHELL_TEST_CONTENT.into(),
                include_str!("../test_data/openai_shell_tool_result.txt"),
            ),
        ],
        expected_session_id.clone(),
    )
    .await;

    let terminal = TerminalFixture::new(vec![]);
    let config = TestConnectionConfig {
        builtins: vec!["developer".to_string()],
        terminal: Some(terminal.clone()),
        ..Default::default()
    };
    let mut conn = C::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    expected_session_id.set(&session.session_id().0);

    let output = session
        .prompt(&prompt, PermissionDecision::AllowOnce)
        .await
        .unwrap();
    assert!(!output.text.is_empty());
    assert_notifications(
        &session.notifications(),
        &[
            Notification::ToolCall,
            Notification::ToolCallContent("content".into()),
            Notification::ToolCallStatus(ToolCallStatus::Completed),
            Notification::AgentMessage,
        ],
    );
    // ACP terminal is not called; shell runs locally.
    terminal.assert_not_called();
    expected_session_id.assert_matches(&session.session_id().0);
}
