//! Per-executor shell sessions. One worker owns the output cursor across all
//! tool calls, including the time a command spends waiting for its editor.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;
use std::time::Duration;

use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::Session;
use galaxy_code_executor_protocol::editor::EditorAction;
use galaxy_code_executor_protocol::editor::EditorInfo;
use galaxy_code_executor_protocol::ExecParams;
use galaxy_code_executor_protocol::ProcessId;
use galaxy_code_executor_protocol::WriteStatus;
use glxy::agents::ExtensionManager;
use glxy::agents::ToolCallContext;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::JsonObject;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::Notify;
use tokio::time::sleep;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::params::parse_args;
use super::params::ShellParams;
use crate::tools::AcpAwareToolMeta;

const MAX_JOBS: usize = 32;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_OUTPUT: usize = 64 * 1024;

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ProcessReadParams {
    /// Process handle returned by the shell.
    process: String,
    /// Wait up to this many milliseconds for completion or an editor. Defaults to 1000.
    wait_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ProcessWriteParams {
    process: String,
    /// Exact input sent to stdin. Include a newline to submit a line.
    input: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ProcessStopParams {
    process: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct CloseEditorParams {
    /// Virtual path of the open draft.
    path: String,
    #[schemars(schema_with = "action_schema")]
    action: EditorAction,
}

fn action_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"string","enum":["save","abort"]})
}

#[derive(Default)]
pub(crate) struct Jobs {
    manager: Weak<ExtensionManager>,
    entries: Mutex<BTreeMap<ProcessId, Arc<Job>>>,
}

struct Job {
    manager: Weak<ExtensionManager>,
    client: ExecServerClient,
    session: Session,
    state: Mutex<State>,
    reader: AsyncMutex<()>,
    // Serialize editor snapshots with an acknowledgement of save/abort.
    editor_io: AsyncMutex<()>,
    changed: Notify,
    stop: CancellationToken,
}

#[derive(Default)]
struct State {
    editor: Option<EditorInfo>,
    result: Option<Result<Completion, String>>,
    output: Output,
}

enum Completion {
    Exited(i32),
    Stopped,
}

#[derive(Default)]
struct Output {
    bytes: VecDeque<u8>,
    truncated: bool,
}

impl Output {
    fn append(&mut self, data: &[u8]) {
        let excess = (self.bytes.len() + data.len()).saturating_sub(MAX_OUTPUT);
        self.truncated |= excess > 0;
        self.bytes.drain(..excess.min(self.bytes.len()));
        self.bytes
            .extend(&data[data.len().saturating_sub(MAX_OUTPUT)..]);
    }
}

impl State {
    fn describe(&self, id: &ProcessId) -> Value {
        let mut info = json!({"process": id});
        match (&self.result, &self.editor) {
            (Some(Ok(Completion::Stopped)), _) => info["state"] = json!("stopped"),
            (Some(Ok(Completion::Exited(code))), _) => {
                info["state"] = json!("exited");
                info["exit_code"] = json!(code);
            }
            (Some(Err(message)), _) => {
                info["state"] = json!("failed");
                info["error"] = json!(message);
            }
            (None, Some(editor)) => {
                info["state"] = json!("waiting_for_editor");
                info["path"] = json!(editor.path);
                info["original"] = json!(editor.original.to_string_lossy());
            }
            (None, None) => info["state"] = json!("running"),
        }
        info
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        for job in self.entries.get_mut().unwrap().values() {
            job.stop.cancel();
        }
    }
}

impl Jobs {
    pub(crate) fn new(manager: Weak<ExtensionManager>) -> Self {
        Self {
            manager,
            entries: Mutex::default(),
        }
    }

    pub(crate) fn has_processes(&self) -> bool {
        !self.entries.lock().unwrap().is_empty()
    }

    pub(crate) fn has_editor(&self) -> bool {
        self.entries
            .lock()
            .unwrap()
            .values()
            .any(|job| job.state.lock().unwrap().editor.is_some())
    }

    pub(crate) fn inventory(&self) -> Value {
        Value::Array(
            self.entries
                .lock()
                .unwrap()
                .iter()
                .map(|(id, job)| job.state.lock().unwrap().describe(id))
                .collect(),
        )
    }

    pub(crate) fn editor(&self, path: &str) -> Result<ProcessId> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find_map(|(id, job)| {
                let state = job.state.lock().unwrap();
                state
                    .editor
                    .as_ref()
                    .filter(|draft| draft.path == path)
                    .map(|_| id.clone())
            })
            .with_context(|| format!("No open editor for {path} on this executor"))
    }

    fn lookup(&self, process: &str) -> Result<Arc<Job>> {
        self.entries
            .lock()
            .unwrap()
            .get(process)
            .cloned()
            .with_context(|| format!("Unknown process {process} on this executor"))
    }

    pub(crate) async fn start(
        &self,
        client: &ExecServerClient,
        params: ShellParams,
        cwd: PathBuf,
        ctx: &ToolCallContext,
        cancel: CancellationToken,
    ) -> Result<CallToolResult> {
        ensure!(!cancel.is_cancelled(), "Shell call cancelled");
        let id = ProcessId::new(format!("shell-{}", uuid::Uuid::now_v7()));
        let request = ExecParams {
            process_id: id.clone(),
            argv: if cfg!(windows) {
                vec!["cmd.exe".into(), "/C".into(), params.command]
            } else {
                vec!["/bin/bash".into(), "-lc".into(), params.command]
            },
            cwd,
            env: HashMap::from([
                ("PAGER".into(), "cat".into()),
                ("GIT_PAGER".into(), "cat".into()),
            ]),
            tty: params.tty.unwrap_or(false),
            arg0: None,
            editor: true,
        };
        let job = Arc::new(Job {
            manager: self.manager.clone(),
            client: client.clone(),
            session: client.register_session(&id).await?,
            state: Mutex::default(),
            reader: AsyncMutex::default(),
            editor_io: AsyncMutex::default(),
            changed: Notify::new(),
            stop: CancellationToken::new(),
        });
        let inserted = {
            let mut entries = self.entries.lock().unwrap();
            if entries.len() < MAX_JOBS {
                entries.insert(id, job.clone());
                true
            } else {
                false
            }
        };
        if !inserted {
            job.session.unregister().await;
            bail!("Process limit reached. Collect completed processes or stop a running one.");
        }
        let guard = job.stop.clone().drop_guard();
        // The handle must already accept stdin even for yield_ms = 0. Keep
        // startup in the worker so cancellation cannot strand a starting job.
        let (ready, started) = tokio::sync::oneshot::channel();
        tokio::spawn(job.clone().run(request, params.timeout_secs, ready));
        let launched = started
            .await
            .context("Shell worker exited during startup")?;
        let wait_ms = match (launched, params.yield_ms, params.timeout_secs) {
            (false, _, _) => None,
            (true, None, None) => Some(30_000),
            (true, yield_ms, _) => yield_ms,
        };
        let result = self.wait(&job, wait_ms, ctx, cancel).await?;
        guard.disarm();
        Ok(result)
    }

    pub(crate) async fn call(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
        ctx: &ToolCallContext,
        cancel: CancellationToken,
    ) -> Result<CallToolResult> {
        ensure!(!cancel.is_cancelled(), "Process call cancelled");
        let (job, wait_ms) = match name {
            "process_read" => {
                let p: ProcessReadParams = parse_args(arguments).map_err(anyhow::Error::msg)?;
                (self.lookup(&p.process)?, p.wait_ms.unwrap_or(1000))
            }
            "process_write" => {
                let p: ProcessWriteParams = parse_args(arguments).map_err(anyhow::Error::msg)?;
                let job = self.lookup(&p.process)?;
                let response = job.session.write(p.input.into_bytes()).await?;
                ensure!(
                    response.status == WriteStatus::Accepted,
                    "Input rejected: {:?}",
                    response.status
                );
                return Ok(CallToolResult::success(vec![Content::text(
                    "Input accepted",
                )]));
            }
            "process_stop" => {
                let p: ProcessStopParams = parse_args(arguments).map_err(anyhow::Error::msg)?;
                let job = self.lookup(&p.process)?;
                job.stop.cancel();
                (job, 1000)
            }
            "close_editor" => {
                let p: CloseEditorParams = parse_args(arguments).map_err(anyhow::Error::msg)?;
                let id = self.editor(&p.path)?;
                let job = self.lookup(&id)?;
                let io = job.editor_io.lock().await;
                job.client.editor_close(&id, &p.path, p.action).await?;
                job.state.lock().unwrap().editor = None;
                drop(io);
                job.refresh_tools().await;
                (job, 1000)
            }
            _ => bail!("Unknown process tool {name}"),
        };
        self.wait(&job, Some(wait_ms), ctx, cancel).await
    }

    async fn wait(
        &self,
        job: &Job,
        wait_ms: Option<u64>,
        ctx: &ToolCallContext,
        cancel: CancellationToken,
    ) -> Result<CallToolResult> {
        let _reader = job
            .reader
            .try_lock()
            .context("Another call is reading this process")?;
        let id = job.session.process_id();
        let mut output = Output::default();
        let mut stream_budget = MAX_OUTPUT;
        let mut expired = false;
        let timer = async {
            match wait_ms {
                Some(ms) => sleep(Duration::from_millis(ms)).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(timer);
        loop {
            let (mut data, done) = {
                let mut state = job.state.lock().unwrap();
                let done = if state.result.is_some()
                    || (!job.stop.is_cancelled() && (state.editor.is_some() || expired))
                {
                    Some((
                        state.describe(id),
                        state.result.is_some(),
                        !matches!(
                            state.result,
                            None | Some(Ok(Completion::Exited(0) | Completion::Stopped))
                        ),
                    ))
                } else {
                    None
                };
                (std::mem::take(&mut state.output), done)
            };
            let bytes = data.bytes.make_contiguous();
            output.append(bytes);
            output.truncated |= data.truncated;
            let stream_bytes = &bytes[..bytes.len().min(stream_budget)];
            if let Some(stream) = ctx
                .output_stream
                .as_ref()
                .filter(|_| !stream_bytes.is_empty())
            {
                stream_budget -= stream_bytes.len();
                if stream
                    .send(String::from_utf8_lossy(stream_bytes).into_owned())
                    .is_err()
                {
                    tracing::warn!("Shell output receiver closed for {id}");
                    stream_budget = 0;
                }
            }
            if let Some((mut info, finished, failed)) = done {
                if finished {
                    self.entries.lock().unwrap().remove(id);
                }
                info["output"] = json!(String::from_utf8_lossy(output.bytes.make_contiguous()));
                info["truncated"] = json!(output.truncated);
                let content = vec![Content::text(info.to_string()).with_priority(0.0)];
                let result = if failed {
                    CallToolResult::error(content)
                } else {
                    CallToolResult::success(content)
                };
                return Ok(
                    if ctx.output_stream.is_some() && finished && !failed && !output.truncated {
                        result.with_acp_aware_meta()
                    } else {
                        result
                    },
                );
            }
            tokio::select! {
                _ = job.changed.notified() => {}
                _ = &mut timer, if !expired => expired = true,
                _ = cancel.cancelled(), if !job.stop.is_cancelled() => job.stop.cancel(),
            }
        }
    }
}

impl Job {
    async fn refresh_tools(&self) {
        if let Some(manager) = self.manager.upgrade() {
            manager.invalidate_tools_cache_and_bump_version().await;
        }
    }

    async fn run(
        self: Arc<Self>,
        request: ExecParams,
        timeout_secs: Option<u64>,
        ready: tokio::sync::oneshot::Sender<bool>,
    ) {
        let startup = timeout(CONTROL_TIMEOUT, self.client.exec(request))
            .await
            .context("Executor did not acknowledge start. Command outcome unknown")
            .and_then(|response| response.context("Failed to start command"));
        if ready.send(startup.is_ok()).is_err() {
            self.stop.cancel();
        }
        let run = async {
            startup?;
            let mut cursor = 0;
            loop {
                let io = self.editor_io.lock().await;
                let response = timeout(
                    CONTROL_TIMEOUT,
                    self.session.read(Some(cursor), None, Some(200)),
                )
                .await
                .context("Executor read timed out. Command outcome unknown")??;
                let editing = response.editor.is_some();
                let editor_changed = {
                    let mut state = self.state.lock().unwrap();
                    let was_editing = state.editor.is_some();
                    for chunk in response.chunks {
                        state.output.append(&chunk.chunk.0);
                        cursor = chunk.seq;
                    }
                    state.editor = response.editor;
                    was_editing != editing
                };
                drop(io);
                if editor_changed {
                    self.refresh_tools().await;
                }
                self.changed.notify_one();
                if let Some(message) = response.failure {
                    bail!("Executor failure: {message}. Command outcome unknown.");
                }
                if response.closed {
                    return response
                        .exit_code
                        .map(Completion::Exited)
                        .context("Process closed without exit code");
                }
                // A pending editor or exit returns immediately even with a wait.
                if editing || response.exited {
                    sleep(Duration::from_millis(100)).await;
                }
            }
        };
        let deadline = async {
            match timeout_secs {
                Some(secs) => sleep(Duration::from_secs(secs)).await,
                None => std::future::pending::<()>().await,
            }
        };
        let mut result = tokio::select! {
            result = run => result,
            _ = self.stop.cancelled() => Ok(Completion::Stopped),
            _ = deadline => Err(anyhow::anyhow!("Command timed out")),
        };
        if !matches!(result, Ok(Completion::Exited(_))) {
            let termination = timeout(CONTROL_TIMEOUT, self.session.terminate())
                .await
                .context("No stop acknowledgement. Command outcome unknown")
                .and_then(|response| response.map_err(anyhow::Error::from));
            if let Err(err) = termination {
                let message = format!("Failed to terminate command: {err}");
                result = match result {
                    Ok(_) => Err(anyhow::Error::msg(message)),
                    Err(failure) => Err(failure.context(message)),
                };
            }
        }
        self.session.unregister().await;
        let editor_closed = {
            let mut state = self.state.lock().unwrap();
            state.result = Some(result.map_err(|err| format!("{err:#}")));
            state.editor.take().is_some()
        };
        if editor_closed {
            self.refresh_tools().await;
        }
        self.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn bounded_output_retains_latest_bytes_and_reports_loss() {
        let mut output = Output::default();
        output.append(&vec![b'a'; MAX_OUTPUT + 5]);
        output.append(b"bc");
        assert!(output.truncated);
        let mut expected = vec![b'a'; MAX_OUTPUT - 2];
        expected.extend(b"bc");
        assert_eq!(output.bytes.make_contiguous(), expected);
    }

    #[test]
    fn editor_inventory_includes_both_paths_without_exposing_output() {
        let state = State {
            editor: Some(EditorInfo {
                path: "editor://draft".into(),
                original: "/work/message".into(),
            }),
            ..Default::default()
        };
        assert_eq!(
            state.describe(&ProcessId::new("shell-1")),
            json!({"process":"shell-1","state":"waiting_for_editor","path":"editor://draft","original":"/work/message"})
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn yields_then_accepts_input_and_collects_each_byte_once() -> Result<()> {
        use galaxy_code_executor_client::UnixExecServerConnectArgs;

        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("jobs.sock");
        let listener = format!("unix://{}", socket.display());
        let server =
            tokio::spawn(
                async move { galaxy_code_executor::run_main_with_listen_url(&listener).await },
            );
        let timeout = Duration::from_secs(5);
        tokio::time::timeout(timeout, async {
            while !socket.exists() {
                assert!(!server.is_finished());
                tokio::task::yield_now().await;
            }
        })
        .await?;
        let client = ExecServerClient::connect_unix(UnixExecServerConnectArgs {
            socket_path: socket,
            client_name: "test".into(),
            connect_timeout: timeout,
            initialize_timeout: timeout,
        })
        .await?;
        let jobs = Jobs::default();
        let ctx = ToolCallContext::new("test".into(), None, None);
        let cancel = CancellationToken::new();
        let start = jobs
            .start(
                &client,
                ShellParams {
                    command: r#"printf ready; read -r line; printf 'got-%s' "$line""#.into(),
                    workdir: None,
                    timeout_secs: Some(10),
                    yield_ms: Some(0),
                    tty: Some(true),
                },
                dir.path().into(),
                &ctx,
                cancel.clone(),
            )
            .await?;
        let initial: Value = serde_json::from_str(&start.content[0].as_text().unwrap().text)?;
        assert_eq!(initial["state"], "running");
        let process = &initial["process"];
        let args = json!({"process":process, "input":"hello\n"});
        jobs.call(
            "process_write",
            args.as_object().cloned(),
            &ctx,
            cancel.clone(),
        )
        .await?;
        let args = json!({"process":process, "wait_ms":5000});
        let read = jobs
            .call("process_read", args.as_object().cloned(), &ctx, cancel)
            .await?;
        let end: Value = serde_json::from_str(&read.content[0].as_text().unwrap().text)?;
        let output = format!(
            "{}{}",
            initial["output"].as_str().unwrap(),
            end["output"].as_str().unwrap()
        );
        assert_eq!(output.matches("ready").count(), 1);
        assert!(output.contains("got-hello"), "{output:?}");
        assert_eq!(end["exit_code"], 0);
        assert_eq!(jobs.inventory(), json!([]));
        let parked = ShellParams {
            command: "exec sleep 30".into(),
            workdir: None,
            timeout_secs: Some(5),
            yield_ms: Some(0),
            tty: None,
        };
        let start = jobs
            .start(
                &client,
                parked,
                dir.path().into(),
                &ctx,
                CancellationToken::new(),
            )
            .await?;
        let initial: Value = serde_json::from_str(&start.content[0].as_text().unwrap().text)?;
        let args = json!({"process": initial["process"]});
        let stopped = jobs
            .call(
                "process_stop",
                args.as_object().cloned(),
                &ctx,
                CancellationToken::new(),
            )
            .await?;
        let terminal: Value = serde_json::from_str(&stopped.content[0].as_text().unwrap().text)?;
        assert_eq!(terminal["state"], "stopped");
        assert_eq!(jobs.inventory(), json!([]));
        client.close();
        server.abort();
        Ok(())
    }
}
