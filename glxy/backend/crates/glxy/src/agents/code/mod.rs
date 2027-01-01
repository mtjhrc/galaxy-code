//! Monty pauses at each host call. Only the outer code request is recorded in
//! provider history. Every inner action goes through the agent's inspection and
//! approval loop under its real name and a fresh confirmation ID.
mod background;
pub(super) use background::Scripts;
mod coroutines;
pub(super) use coroutines::Coroutines;
pub mod worker;

use super::extension_manager::deferred::resolve_wrapper;
use super::extension_manager::deferred::DeferredTool;
use super::extension_manager::deferred::CALL_TOOL;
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

const CODE: &str = "code";
const MAX_BYTES: usize = 64 * 1024;
const MAX_INPUT: usize = 4 * 1024 * 1024;
const MAX_CALLS: usize = 64;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// Start a fresh async Python script (up to 64 KiB).
    code: Option<String>,
    /// Return a task ID now and wake the model on notifications, yield or completion.
    #[serde(default)]
    background: bool,
    /// Continue a paused script with this single-use ID and the supplied value.
    resume: Option<String>,
    /// JSON sent to the waiting yield_to_model expression. Omit for None.
    value: Option<Value>,
    /// Cancel a running task or discard a paused script by ID.
    cancel: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invocation {
    name: String,
    arguments: JsonObject,
}

#[derive(Serialize, Deserialize)]
enum Event {
    List(String),
    Calls(Vec<Invocation>),
    Sleep(Duration),
    Notify { data: Value, output: String },
    Yield { data: Value, output: String },
    Done(String),
    Error(String),
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum CallOutcome {
    Value(Value),
    Error(String),
}

#[derive(Debug, PartialEq)]
enum PendingCall {
    Response { id: String, name: String },
    Error(String),
}

struct Worker {
    child: Child,
    reader: BufReader<ChildStdout>,
    calls: usize,
}

impl Worker {
    fn start(code: String) -> Result<(Self, Value)> {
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
        let count = match &event {
            Event::List(_) | Event::Yield { .. } | Event::Notify { .. } | Event::Sleep(_) => 1,
            Event::Calls(batch) => {
                ensure!(!batch.is_empty(), "Empty tool batch");
                batch.len()
            }
            Event::Done(_) | Event::Error(_) => 0,
        };
        if count > 0 {
            self.calls += count;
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
            match event {
                Event::Done(text) => return Ok(Step::Complete(text)),
                Event::Error(error) => bail!("{error}"),
                Event::Sleep(delay) => {
                    ensure!(delay <= Duration::from_secs(3600), "sleep exceeds one hour");
                    tokio::time::sleep(delay).await;
                    input = Value::Null;
                }
                Event::Notify { data, output } => {
                    return Ok(Step::Notification(Box::new(self), data, output))
                }
                Event::Yield { data, output } => {
                    let resume = agent.coroutines.park(session, self).await?;
                    return Ok(Step::Paused(serde_json::json!({
                        "status":"yielded", "resume":resume, "data":data, "output":output
                    })));
                }
                Event::List(query) => {
                    let mut catalog = catalog(agent, session).await?;
                    catalog.extend(agent.extension_manager.deferred_tools(session).await?);
                    let query = query.to_lowercase();
                    catalog.sort_by(|a, b| a.tool.name.cmp(&b.tool.name));
                    let entries = catalog
                        .iter()
                        .filter(|entry| entry.matches(&query))
                        .map(|entry| {
                            let mut definition = entry.definition();
                            if let Some(owner) = super::extension_manager::get_tool_owner(
                                &entry.tool,
                            )
                            .filter(|owner| {
                                owner != super::extension_manager::deferred::DISCOVERY_ROUTER
                            }) {
                                definition["configured_server"] = owner.into();
                            }
                            definition
                        })
                        .collect();
                    input = Value::Array(entries);
                }
                Event::Calls(batch) => {
                    let catalog = catalog(agent, session).await?;
                    let deferred = agent.extension_manager.deferred_tools(session).await?;
                    let (mut actions, pending) = resolve_invocations(batch, &catalog, &deferred);
                    for action in &mut actions {
                        if action
                            .tool_call
                            .as_ref()
                            .is_ok_and(|call| call.name == CALL_TOOL)
                        {
                            resolve_wrapper(action, &deferred, &agent.config.permission_manager);
                        }
                    }
                    if actions.is_empty() {
                        input = collect_results(pending, &mut Responses::new())?;
                    } else {
                        return Ok(Step::Action(Box::new((self, actions, pending))));
                    }
                }
            }
        }
    }
}

async fn catalog(agent: &Agent, session: &str) -> Result<Vec<DeferredTool>> {
    let mut catalog: Vec<_> = agent
        .list_tools(session, None)
        .await?
        .into_iter()
        .chain(agent.extension_manager.code_only_tools(session).await?)
        .filter(is_tool_visible_to_model)
        .map(|tool| DeferredTool {
            tool,
            instructions: None,
        })
        .collect();
    catalog.retain(|entry| entry.tool.name != CODE);
    Ok(catalog)
}

fn resolve_invocations(
    invocations: Vec<Invocation>,
    catalog: &[DeferredTool],
    deferred: &[DeferredTool],
) -> (Vec<ToolRequest>, Vec<PendingCall>) {
    let mut actions = Vec::with_capacity(invocations.len());
    let mut calls = Vec::with_capacity(invocations.len());
    for Invocation { name, arguments } in invocations {
        let Some(entry) = catalog
            .iter()
            .chain(deferred)
            .find(|entry| entry.tool.name == name)
        else {
            calls.push(PendingCall::Error(format!(
                "Unavailable tool {name}. Check tools() for live names."
            )));
            continue;
        };
        let id = Uuid::new_v4().to_string();
        actions.push(ToolRequest {
            id: id.clone(),
            tool_call: Ok(
                CallToolRequestParams::new(entry.tool.name.to_string()).with_arguments(arguments)
            ),
            metadata: None,
            tool_meta: entry.tool.meta.clone().map(|m| Value::Object(m.0)),
        });
        calls.push(PendingCall::Response { id, name });
    }
    (actions, calls)
}

#[derive(Default)]
pub(super) struct Programs {
    queued: VecDeque<ToolRequest>,
    suspended: Option<(ToolRequest, Worker, Vec<PendingCall>)>,
}

enum Step {
    Paused(Value),
    Notification(Box<Worker>, Value, String),
    Action(Box<(Worker, Vec<ToolRequest>, Vec<PendingCall>)>),
    Complete(String),
}

type Responses = HashMap<String, Message>;

impl Script {
    async fn run(request: &ToolRequest, agent: &Agent, session: &str) -> Result<Step> {
        ensure!(
            agent
                .extension_manager
                .get_tools(session, None)
                .await?
                .iter()
                .any(|tool| tool.name == CODE),
            "code unavailable for this model"
        );
        let arguments = request
            .tool_call
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .arguments
            .clone()
            .context("missing script arguments")?;
        let Script {
            background,
            code,
            resume,
            value,
            cancel,
        } = serde_json::from_value(Value::Object(arguments))?;
        let (worker, input) = match (code, resume, cancel, value) {
            (Some(source), None, None, None) => Worker::start(source)?,
            (None, Some(id), None, value) => (
                agent.coroutines.take(session, &id).await?,
                value.unwrap_or(Value::Null),
            ),
            (None, None, Some(id), None) => {
                ensure!(!background, "cancel cannot be run in the background");
                if agent.scripts.cancel(&id).await {
                    return Ok(Step::Complete("Cancelled background script".into()));
                }
                drop(agent.coroutines.take(session, &id).await?);
                return Ok(Step::Complete("Cancelled paused script".to_owned()));
            }
            _ => bail!("Use exactly one of code, resume with optional value, or cancel"),
        };
        if background {
            let task = agent.scripts.launch(session, worker, input).await?;
            return Ok(Step::Complete(
                serde_json::json!({"status":"running","task":task}).to_string(),
            ));
        }
        worker.step(input, agent, session).await
    }
}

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
            let (outer, result) = if let Some((outer, worker, pending)) = self.suspended.take() {
                let step = match collect_results(pending, responses) {
                    Ok(input) => worker.step(input, agent, session).await,
                    Err(error) => Err(error),
                };
                (outer, step)
            } else if let Some(outer) = self.queued.pop_front() {
                let result = Script::run(&outer, agent, session).await;
                (outer, result)
            } else {
                return Ok(Vec::new());
            };
            let output = match result {
                Ok(Step::Action(next)) => {
                    let (worker, actions, pending) = *next;
                    prepare(&actions, responses);
                    self.suspended = Some((outer, worker, pending));
                    return Ok(actions);
                }
                Ok(Step::Notification(worker, data, output)) => {
                    match agent.scripts.launch(session, *worker, Value::Null).await {
                        Ok(task) => CallToolResult::success(vec![Content::text(serde_json::json!({"status":"running","task":task,"data":data,"output":output}).to_string())]),
                        Err(err) => CallToolResult::error(vec![Content::text(format!("{err:#}"))]),
                    }
                }
                Ok(Step::Paused(body)) => {
                    CallToolResult::success(vec![Content::text(body.to_string())])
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

fn prepare(actions: &[ToolRequest], responses: &mut Responses) {
    for action in actions {
        responses.insert(action.id.clone(), Message::user().with_generated_id());
    }
}

fn collect_results(pending: Vec<PendingCall>, responses: &mut Responses) -> Result<Value> {
    let outcomes = pending
        .into_iter()
        .map(|call| match call {
            PendingCall::Response { id, name } => {
                let message = responses
                    .remove(&id)
                    .context("missing nested tool response")?;
                tool_value(&name, message)
            }
            PendingCall::Error(error) => Ok(CallOutcome::Error(error)),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::to_value(outcomes)?)
}

fn tool_value(name: &str, response: Message) -> Result<CallOutcome> {
    let tool_response = response
        .content
        .iter()
        .find_map(|c| c.as_tool_response())
        .context("nested tool returned no response")?;
    let result = match tool_response.tool_result.as_ref() {
        Ok(result) => result,
        Err(error) => return Ok(CallOutcome::Error(error.to_string())),
    };
    if result.is_error == Some(true) {
        return Ok(CallOutcome::Error(
            result
                .content
                .iter()
                .filter_map(|c| c.as_text())
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    if let Some(value) = &result.structured_content {
        return Ok(CallOutcome::Value(value.clone()));
    }
    if let [content] = result.content.as_slice() {
        if let Some(text) = content.as_text() {
            // Preserve the exact contents of files that happen to contain JSON.
            if name == "read" {
                return Ok(CallOutcome::Value(Value::String(text.text.clone())));
            }
            return Ok(CallOutcome::Value(
                serde_json::from_str(&text.text)
                    .unwrap_or_else(|_| Value::String(text.text.clone())),
            ));
        }
    }
    Ok(CallOutcome::Value(serde_json::to_value(&result.content)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rmcp::model::Tool;
    use serde_json::json;

    #[test]
    fn tool_results_preserve_success_and_error_outcomes() {
        let success = Message::user().with_tool_response(
            "call",
            Ok(CallToolResult::success(vec![Content::text(
                r#"{"ok":true}"#,
            )])),
        );
        assert_eq!(
            tool_value("available", success).unwrap(),
            CallOutcome::Value(json!({"ok": true}))
        );

        let error = Message::user().with_tool_response(
            "call",
            Ok(CallToolResult::error(vec![Content::text("boom")])),
        );
        assert_eq!(
            tool_value("available", error).unwrap(),
            CallOutcome::Error("boom".to_string())
        );
    }

    #[test]
    fn unavailable_tools_become_errors_without_blocking_valid_batch_calls() {
        let catalog = vec![DeferredTool {
            tool: Tool::new("available", "Available tool", JsonObject::new()),
            instructions: None,
        }];
        let (actions, calls) = resolve_invocations(
            vec![
                Invocation {
                    name: "missing".to_string(),
                    arguments: JsonObject::new(),
                },
                Invocation {
                    name: "available".to_string(),
                    arguments: JsonObject::new(),
                },
            ],
            &catalog,
            &[],
        );

        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0].tool_call.as_ref().unwrap(),
            &CallToolRequestParams::new("available").with_arguments(JsonObject::new())
        );
        assert_eq!(
            calls,
            vec![
                PendingCall::Error(
                    "Unavailable tool missing. Check tools() for live names.".to_string()
                ),
                PendingCall::Response {
                    id: actions[0].id.clone(),
                    name: "available".into()
                },
            ]
        );
    }

    #[test]
    fn missing_nested_response_remains_a_host_error() {
        assert!(tool_value("available", Message::user()).is_err());
    }
}
