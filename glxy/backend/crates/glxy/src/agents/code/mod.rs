//! Monty pauses at each host call. Only the outer code request is recorded in
//! provider history. Every inner action goes through the agent's inspection and
//! approval loop under its real name and a fresh confirmation ID.
pub mod worker;

use super::extension_manager::deferred::DeferredTool;
use super::reply_parts::is_tool_visible_to_model;
use super::Agent;
use crate::conversation::message::Message;
use crate::conversation::message::ToolRequest;
use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use rmcp::model::CallToolRequestParams;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::JsonObject;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::process::Child;
use tokio::process::ChildStdout;
use tokio::process::Command;
use tokio::time::timeout;
use uuid::Uuid;

const CODE: &str = "executor-tools__code";
const MAX_BYTES: usize = 64 * 1024;
const MAX_INPUT: usize = 4 * 1024 * 1024;
const MAX_CALLS: usize = 64;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// Python source code, up to 64 KiB.
    code: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Request {
    List(String),
    Call { name: String, arguments: JsonObject },
}

#[derive(Serialize, Deserialize)]
enum Event {
    Request(Request),
    Done(String),
    Error(String),
}

struct Worker {
    child: Child,
    reader: BufReader<ChildStdout>,
    calls: usize,
}

impl Worker {
    fn start(request: &ToolRequest) -> Result<(Self, Value)> {
        let arguments = request
            .tool_call
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .arguments
            .clone()
            .context("missing code")?;
        let Script { code } = serde_json::from_value(Value::Object(arguments))?;
        ensure!(code.len() <= MAX_BYTES, "code exceeds {MAX_BYTES} bytes");
        let mut child = Command::new(std::env::current_exe()?)
            .arg(worker::WORKER_ARG)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let reader = BufReader::new(child.stdout.take().context("missing worker stdout")?);
        Ok((
            Self {
                child,
                reader,
                calls: 0,
            },
            Value::String(code),
        ))
    }

    async fn exchange(&mut self, value: Value) -> Result<Event> {
        let mut bytes = serde_json::to_vec(&value)?;
        ensure!(
            bytes.len() <= MAX_INPUT,
            "tool result exceeds {MAX_INPUT} bytes"
        );
        bytes.push(b'\n');
        let stdin = self.child.stdin.as_mut().context("missing worker stdin")?;
        stdin.write_all(&bytes).await?;
        let mut line = Vec::new();
        (&mut self.reader)
            .take((MAX_BYTES * 8) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if line.is_empty() {
            bail!(
                "Monty worker exited before replying ({})",
                self.child.wait().await?
            );
        }
        ensure!(
            line.ends_with(b"\n"),
            "Monty response too large or incomplete"
        );
        let event: Event = serde_json::from_slice(&line)?;
        if matches!(event, Event::Request(_)) {
            self.calls += 1;
            ensure!(
                self.calls <= MAX_CALLS,
                "code exceeded {MAX_CALLS} host calls"
            );
        } else {
            ensure!(self.child.wait().await?.success(), "Monty worker failed");
        }
        Ok(event)
    }

    async fn step(mut self, mut input: Value, agent: &Agent, session: &str) -> Result<Step> {
        loop {
            let event = timeout(Duration::from_secs(8), self.exchange(input))
                .await
                .context("Monty timed out")??;
            let request = match event {
                Event::Done(text) => return Ok(Step::Complete(text)),
                Event::Error(error) => bail!("{error}"),
                Event::Request(request) => request,
            };
            let mut catalog: Vec<_> = agent
                .list_tools(session, None)
                .await
                .into_iter()
                .filter(is_tool_visible_to_model)
                .map(|tool| DeferredTool {
                    tool,
                    instructions: None,
                })
                .collect();
            catalog.extend(agent.extension_manager.deferred_tools(session).await?);
            catalog.retain(|entry| {
                !matches!(entry.tool.name.as_ref(), CODE | "executor-tools__call_tool")
            });
            match request {
                Request::List(query) => {
                    let query = query.to_lowercase();
                    catalog.sort_by(|a, b| a.tool.name.cmp(&b.tool.name));
                    let entries = catalog
                        .iter()
                        .filter(|entry| entry.matches(&query))
                        .map(DeferredTool::definition)
                        .collect();
                    input = Value::Array(entries);
                }
                Request::Call { name, arguments } => {
                    let short = format!("executor-tools__{name}");
                    let entry = catalog
                        .iter()
                        .find(|e| e.tool.name == name)
                        .or_else(|| catalog.iter().find(|e| e.tool.name == short))
                        .with_context(|| {
                            format!("Unavailable tool {name}. Check tools() for live names.")
                        })?;
                    let id = Uuid::new_v4().to_string();
                    let action = ToolRequest {
                        id,
                        tool_call: Ok(CallToolRequestParams::new(entry.tool.name.to_string())
                            .with_arguments(arguments)),
                        metadata: None,
                        tool_meta: entry.tool.meta.clone().map(|m| Value::Object(m.0)),
                    };
                    return Ok(Step::Action(Box::new((self, action))));
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Programs {
    queued: VecDeque<ToolRequest>,
    suspended: Option<(ToolRequest, Worker, String)>,
}

enum Step {
    Action(Box<(Worker, ToolRequest)>),
    Complete(String),
}

type Responses = HashMap<String, Message>;

impl Programs {
    pub fn enqueue(&mut self, approved: &mut Vec<ToolRequest>) {
        approved.retain(|request| {
            if request
                .tool_call
                .as_ref()
                .is_ok_and(|call| call.name == CODE)
            {
                self.queued.push_back(request.clone());
                false
            } else {
                true
            }
        });
    }

    pub async fn advance(
        &mut self,
        agent: &Agent,
        session: &str,
        responses: &mut Responses,
    ) -> Result<Vec<ToolRequest>> {
        loop {
            let (outer, state) = if let Some((outer, worker, id)) = self.suspended.take() {
                let response = responses
                    .remove(&id)
                    .context("missing nested tool response")?;
                (outer, tool_value(response).map(|value| (worker, value)))
            } else if let Some(outer) = self.queued.pop_front() {
                let state = match agent
                    .extension_manager
                    .get_prefixed_tools(session, None)
                    .await
                {
                    Ok(tools) if tools.iter().any(|tool| tool.name == CODE) => {
                        Worker::start(&outer)
                    }
                    Ok(_) => Err(anyhow::anyhow!("code unavailable for this model")),
                    Err(err) => Err(err.into()),
                };
                (outer, state)
            } else {
                return Ok(Vec::new());
            };
            let result = match state {
                Ok((worker, input)) => worker.step(input, agent, session).await,
                Err(error) => Err(error),
            };
            let output = match result {
                Ok(Step::Action(next)) => {
                    let (worker, action) = *next;
                    responses.insert(action.id.clone(), Message::user().with_generated_id());
                    self.suspended = Some((outer, worker, action.id.clone()));
                    return Ok(vec![action]);
                }
                Ok(Step::Complete(text)) => CallToolResult::success(vec![Content::text(text)]),
                Err(err) => CallToolResult::error(vec![Content::text(format!("{err:#}"))]),
            };
            responses
                .get_mut(&outer.id)
                .context("missing code response")?
                .add_tool_response_with_metadata(outer.id, Ok(output), outer.metadata.as_ref());
        }
    }
}

fn tool_value(response: Message) -> Result<Value> {
    let result = response
        .content
        .iter()
        .find_map(|c| c.as_tool_response())
        .context("nested tool returned no response")?
        .tool_result
        .as_ref()
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    if result.is_error == Some(true) {
        bail!(
            "{}",
            result
                .content
                .iter()
                .filter_map(|c| c.as_text())
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    if let Some(value) = &result.structured_content {
        return Ok(value.clone());
    }
    if let [content] = result.content.as_slice() {
        if let Some(text) = content.as_text() {
            return Ok(serde_json::from_str(&text.text)
                .unwrap_or_else(|_| Value::String(text.text.clone())));
        }
    }
    Ok(serde_json::to_value(&result.content)?)
}
