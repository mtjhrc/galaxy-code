use super::*;
use crate::common_tests::fixtures::FsFixture;
use crate::common_tests::fixtures::PermissionDecision;
use agent_client_protocol::v1::schema::ReadTextFileRequest;
use agent_client_protocol::v1::schema::ReadTextFileResponse;
use agent_client_protocol::v1::schema::WriteTextFileRequest;
use agent_client_protocol::v1::schema::WriteTextFileResponse;
use glxy::conversation::message::Message;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolRequestParams;
use serde_json::json;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone)]
enum FileAction {
    Read(PathBuf),
    Write(PathBuf, String),
    Edit(PathBuf, String, String),
    ApplyPatch(String),
}

struct FileToolProvider {
    model: ModelConfig,
    executor: Arc<Mutex<String>>,
    actions: Vec<FileAction>,
    expected_replies: Vec<String>,
}

#[async_trait::async_trait]
impl Provider for FileToolProvider {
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
            .flat_map(|message| &message.content)
            .filter_map(|content| content.as_tool_response_text())
            .collect();
        assert!(
            replies.len() <= self.actions.len(),
            "unexpected extra tool reply: {replies:?}"
        );
        assert_eq!(self.expected_replies.len(), self.actions.len());
        let expected: Vec<_> = self.expected_replies[..replies.len()]
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(replies, expected);

        let message = if replies.len() == self.actions.len() {
            Message::assistant().with_text("done")
        } else {
            let step = replies.len();
            let executor = self.executor.lock().unwrap().clone();
            assert!(!executor.is_empty(), "executor ID was not set");
            let (name, arguments) = match &self.actions[step] {
                FileAction::Read(path) => (
                    "read",
                    json!({"executor":executor,"path":path.to_string_lossy()}),
                ),
                FileAction::Write(path, content) => (
                    "write",
                    json!({"executor":executor,"path":path.to_string_lossy(),"content":content}),
                ),
                FileAction::Edit(path, before, after) => (
                    "edit",
                    json!({"executor":executor,"path":path.to_string_lossy(),"before":before,"after":after}),
                ),
                FileAction::ApplyPatch(patch) => {
                    ("apply_patch", json!({"executor":executor,"patch":patch}))
                }
            };
            let tool_name = name.to_string();
            assert!(
                tools.iter().any(|tool| tool.name == tool_name),
                "missing {tool_name}"
            );
            Message::assistant().with_tool_request(
                format!("file-{step}"),
                Ok(CallToolRequestParams::new(tool_name)
                    .with_arguments(arguments.as_object().unwrap().clone())),
            )
        };
        Ok(Box::pin(futures::stream::iter([Ok((Some(message), None))])))
    }
}

struct ExecutorGuard<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for ExecutorGuard<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn run_file_tools(
    root: &Path,
    mounts: Vec<String>,
    mut config: TestConnectionConfig,
    actions: Vec<FileAction>,
    expected_replies: Vec<String>,
) {
    assert_eq!(actions.len(), expected_replies.len());
    let socket = root.join("executor.sock");
    let uri = format!("unix://{}", socket.display());
    let server_uri = uri.clone();
    let server =
        tokio::spawn(
            async move { galaxy_code_executor::run_main_with_listen_url(&server_uri).await },
        );
    let server = ExecutorGuard(server);
    tokio::time::timeout(Duration::from_secs(3), async {
        while !socket.exists() {
            assert!(!server.0.is_finished());
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let executor = Arc::new(Mutex::new(String::new()));
    let factory_executor = executor.clone();
    config.provider_factory = Some(Arc::new(move |_, model, _| {
        let provider = FileToolProvider {
            model,
            executor: factory_executor.clone(),
            actions: actions.clone(),
            expected_replies: expected_replies.clone(),
        };
        Box::pin(async move { Ok(Arc::new(provider) as Arc<dyn Provider>) })
    }));

    // This fixture exercises both editing interfaces on the same model.
    std::fs::create_dir_all(&config.data_root).unwrap();
    std::fs::write(
        config
            .data_root
            .join(glxy::config::base::BACKEND_CONFIG_FILE),
        format!(
            "model = '{}'\nprovider = 'openai'\n[tools]\nedit = true\napply_patch = true\n",
            config.current_model
        ),
    )
    .unwrap();
    let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
    let mut conn = AcpServerConnection::new(config, openai).await;
    let SessionData { mut session, .. } = conn.new_session().await.unwrap();
    let session_id = session.session_id().0.clone();
    send_custom(
        conn.cx(),
        "_glxy/executor/connect",
        json!({
            "sessionId": session_id.clone(),
            "root": root,
            "mounts": mounts,
            "name": "files",
            "uri": uri,
        }),
    )
    .await
    .unwrap();
    let listed = send_custom(
        conn.cx(),
        "_glxy/executor/list",
        json!({"sessionId": session_id}),
    )
    .await
    .unwrap();
    let executors = listed["executors"].as_array().unwrap();
    assert_eq!(executors.len(), 1);
    *executor.lock().unwrap() = executors[0]["executor"].as_str().unwrap().to_string();

    let output = tokio::time::timeout(
        Duration::from_secs(40),
        session.prompt("Use the file tools", PermissionDecision::AllowOnce),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.text, "done");
}

#[test]
fn disk_file_tools_use_executor_without_mounts() {
    run_test(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "old\n").unwrap();
        let fs = FsFixture::new();
        let config = TestConnectionConfig {
            read_text_file: Some(fs.read_handler("/unused", "from frontend\n")),
            write_text_file: Some(fs.write_handler("/unused", "from frontend\n")),
            data_root: dir.path().join("config"),
            ..Default::default()
        };
        let written = format!("Wrote {} (1 lines)", path.display());
        let patch = format!(
            "*** Begin Patch\n*** Update File: {}\n@@\n-second\n+third\n*** End Patch",
            path.display()
        );

        run_file_tools(
            dir.path(),
            vec![],
            config,
            vec![
                FileAction::Read(path.clone()),
                FileAction::Write(path.clone(), "first\n".into()),
                FileAction::Edit(path.clone(), "first".into(), "second".into()),
                FileAction::ApplyPatch(patch),
            ],
            vec!["old\n".into(), written.clone(), written.clone(), written],
        )
        .await;

        assert_eq!(std::fs::read_to_string(path).unwrap(), "third\n");
        fs.assert_not_called();
    });
}

#[test]
fn mounted_disk_read_uses_acp_frontend_and_remaps_path() {
    run_test(async {
        let host = tempfile::tempdir().unwrap();
        let container = tempfile::tempdir().unwrap();
        let container_file = container.path().join("note.txt");
        std::fs::write(&container_file, "from executor\n").unwrap();
        let host_file = host.path().join("note.txt");
        let fs = FsFixture::new();
        let config = TestConnectionConfig {
            read_text_file: Some(fs.read_handler(host_file.to_str().unwrap(), "from frontend\n")),
            data_root: container.path().join("config"),
            ..Default::default()
        };
        let mount = format!("{}:{}", host.path().display(), container.path().display());

        run_file_tools(
            container.path(),
            vec![mount],
            config,
            vec![FileAction::Read(container_file.clone())],
            vec!["from frontend\n".into()],
        )
        .await;

        fs.assert_called();
        assert_eq!(
            std::fs::read_to_string(container_file).unwrap(),
            "from executor\n"
        );
    });
}

#[test]
fn mounted_disk_read_falls_back_to_executor_on_acp_error() {
    run_test(async {
        let host = tempfile::tempdir().unwrap();
        let container = tempfile::tempdir().unwrap();
        let container_file = container.path().join("note.txt");
        std::fs::write(&container_file, "from executor\n").unwrap();
        let host_file = host.path().join("note.txt");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let handler = Arc::new(
            move |request: &ReadTextFileRequest| -> Result<ReadTextFileResponse, String> {
                captured.lock().unwrap().push(request.path.clone());
                Err("frontend unavailable".to_string())
            },
        );
        let config = TestConnectionConfig {
            read_text_file: Some(handler),
            data_root: container.path().join("config"),
            ..Default::default()
        };
        let mount = format!("{}:{}", host.path().display(), container.path().display());

        run_file_tools(
            container.path(),
            vec![mount],
            config,
            vec![FileAction::Read(container_file)],
            vec!["from executor\n".into()],
        )
        .await;

        assert_eq!(*requests.lock().unwrap(), vec![host_file]);
    });
}

#[test]
fn mounted_disk_write_uses_acp_frontend_and_remaps_path() {
    run_test(async {
        let host = tempfile::tempdir().unwrap();
        let container = tempfile::tempdir().unwrap();
        let container_file = container.path().join("note.txt");
        std::fs::write(&container_file, "from executor\n").unwrap();
        let host_file = host.path().join("note.txt");
        let fs = FsFixture::new();
        let config = TestConnectionConfig {
            write_text_file: Some(fs.write_handler(host_file.to_str().unwrap(), "from frontend\n")),
            data_root: container.path().join("config"),
            ..Default::default()
        };
        let mount = format!("{}:{}", host.path().display(), container.path().display());
        let written = format!("Wrote {} (1 lines)", container_file.display());

        run_file_tools(
            container.path(),
            vec![mount],
            config,
            vec![FileAction::Write(
                container_file.clone(),
                "from frontend\n".into(),
            )],
            vec![written],
        )
        .await;

        fs.assert_called();
        assert_eq!(
            std::fs::read_to_string(container_file).unwrap(),
            "from executor\n"
        );
    });
}

#[test]
fn mounted_disk_write_falls_back_to_executor_on_acp_error() {
    run_test(async {
        let host = tempfile::tempdir().unwrap();
        let container = tempfile::tempdir().unwrap();
        let container_file = container.path().join("note.txt");
        std::fs::write(&container_file, "old\n").unwrap();
        let host_file = host.path().join("note.txt");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let handler = Arc::new(
            move |request: &WriteTextFileRequest| -> Result<WriteTextFileResponse, String> {
                captured
                    .lock()
                    .unwrap()
                    .push((request.path.clone(), request.content.clone()));
                Err("frontend unavailable".to_string())
            },
        );
        let config = TestConnectionConfig {
            write_text_file: Some(handler),
            data_root: container.path().join("config"),
            ..Default::default()
        };
        let mount = format!("{}:{}", host.path().display(), container.path().display());
        let written = format!("Wrote {} (1 lines)", container_file.display());

        run_file_tools(
            container.path(),
            vec![mount],
            config,
            vec![FileAction::Write(
                container_file.clone(),
                "from executor\n".into(),
            )],
            vec![written],
        )
        .await;

        assert_eq!(
            std::fs::read_to_string(container_file).unwrap(),
            "from executor\n"
        );
        assert_eq!(
            *requests.lock().unwrap(),
            vec![(host_file, "from executor\n".to_string())]
        );
    });
}

#[test]
fn mounted_disk_edit_uses_acp_for_read_and_write() {
    run_test(async {
        let host = tempfile::tempdir().unwrap();
        let container = tempfile::tempdir().unwrap();
        let container_file = container.path().join("note.txt");
        std::fs::write(&container_file, "from executor\n").unwrap();
        let host_file = host.path().join("note.txt");
        let events = Arc::new(Mutex::new(Vec::new()));
        let read_events = events.clone();
        let read_handler = Arc::new(
            move |request: &ReadTextFileRequest| -> Result<ReadTextFileResponse, String> {
                read_events
                    .lock()
                    .unwrap()
                    .push(("read", request.path.clone(), String::new()));
                Ok(ReadTextFileResponse::new("old\n"))
            },
        );
        let write_events = events.clone();
        let write_handler = Arc::new(
            move |request: &WriteTextFileRequest| -> Result<WriteTextFileResponse, String> {
                write_events.lock().unwrap().push((
                    "write",
                    request.path.clone(),
                    request.content.clone(),
                ));
                Ok(WriteTextFileResponse::new())
            },
        );
        let config = TestConnectionConfig {
            read_text_file: Some(read_handler),
            write_text_file: Some(write_handler),
            data_root: container.path().join("config"),
            ..Default::default()
        };
        let mount = format!("{}:{}", host.path().display(), container.path().display());
        let written = format!("Wrote {} (1 lines)", container_file.display());

        run_file_tools(
            container.path(),
            vec![mount],
            config,
            vec![FileAction::Edit(
                container_file.clone(),
                "old".into(),
                "new".into(),
            )],
            vec![written],
        )
        .await;

        assert_eq!(
            *events.lock().unwrap(),
            vec![
                ("read", host_file.clone(), String::new()),
                ("write", host_file, "new\n".to_string()),
            ]
        );
        assert_eq!(
            std::fs::read_to_string(container_file).unwrap(),
            "from executor\n"
        );
    });
}
