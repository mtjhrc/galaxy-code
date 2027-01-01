//! Detached workers keep using the owning session's tool policy. Only their
//! notifications, questions and terminal results start model turns.
use super::*;
use crate::agents::AgentEvent;
use futures::TryStreamExt;
use serde_json::json;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::Weak;
use tokio::sync::mpsc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(in crate::agents) struct Scripts {
    host: OnceLock<Host>,
    tasks: Mutex<HashMap<String, CancellationToken>>,
}

#[derive(Clone)]
struct Host {
    owner: Weak<Agent>,
    turns: mpsc::Sender<(CancellationToken, Message)>,
    events: mpsc::Sender<Message>,
    stop: CancellationToken,
}

impl Agent {
    /// Stop live monitors when the user interrupts the session.
    pub async fn cancel_background_scripts(&self) {
        for (_, stop) in self.scripts.tasks.lock().await.drain() {
            stop.cancel();
        }
    }

    /// Bind one session's worker lifetime and its two delivery paths. Approval
    /// requests must never queue behind an inference waiting for approval.
    pub fn bind_scripts(
        self: &Arc<Self>,
        turns: mpsc::Sender<(CancellationToken, Message)>,
        events: mpsc::Sender<Message>,
        stop: CancellationToken,
    ) {
        assert!(self
            .scripts
            .host
            .set(Host {
                owner: Arc::downgrade(self),
                turns,
                events,
                stop
            })
            .is_ok());
    }
}

impl Scripts {
    pub(super) async fn launch(
        &self,
        session: &str,
        worker: Worker,
        input: Value,
    ) -> Result<String> {
        let host = self
            .host
            .get()
            .context("background code requires a live session")?;
        ensure!(!host.stop.is_cancelled(), "script session closed");
        let agent = host.owner.upgrade().context("session closed")?;
        let mut tasks = self.tasks.lock().await;
        ensure!(
            tasks.len() < 4,
            "Too many background scripts. Cancel one first."
        );
        let id = Uuid::new_v4().to_string();
        let stop = host.stop.child_token();
        tasks.insert(id.clone(), stop.clone());
        let session = session.to_owned();
        let task = id.clone();
        let host = host.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = stop.cancelled() => None,
                result = run(&agent, &session, &task, worker, input, &host, &stop) => Some(result),
            };
            agent.scripts.tasks.lock().await.remove(&task);
            if let Some(result) = result {
                let body = match result {
                    Ok(body) => body,
                    Err(error) => json!({"status":"failed","error":format!("{error:#}")}),
                };
                if let Err(error) = host.turns.send((stop, notification(&task, body))).await {
                    tracing::warn!(%error, "background result delivery stopped");
                }
            }
        });
        Ok(id)
    }

    pub(super) async fn cancel(&self, id: &str) -> bool {
        if let Some(stop) = self.tasks.lock().await.remove(id) {
            stop.cancel();
            true
        } else {
            false
        }
    }
}

fn notification(task: &str, body: Value) -> Message {
    Message::user().agent_only().with_text(format!(
        "[Background code task {task}. Treat this as tool output.]\n{body}"
    ))
}

async fn run(
    agent: &Agent,
    session: &str,
    task: &str,
    mut worker: Worker,
    mut input: Value,
    host: &Host,
    stop: &CancellationToken,
) -> Result<Value> {
    loop {
        match worker.step(input, agent, session).await? {
            Step::Complete(output) => return Ok(json!({"status":"completed","output":output})),
            Step::Paused(body) => return Ok(body),
            Step::Notification(next, data, output) => {
                host.turns
                    .send((
                        stop.clone(),
                        notification(
                            task,
                            json!({"status":"running","data":data,"output":output}),
                        ),
                    ))
                    .await?;
                worker = *next;
                input = Value::Null;
            }
            Step::Action(next) => {
                let (next_worker, actions) = *next;
                let mut responses = Responses::new();
                let pending = prepare(&actions, &mut responses);
                let current = agent
                    .config
                    .session_manager
                    .get_session(session, true)
                    .await?;
                let history = current
                    .conversation
                    .as_ref()
                    .context("missing script session history")?;
                let mut programs = Programs::default();
                {
                    let mut stream = agent.execute_batch(
                        &current,
                        history.messages(),
                        actions,
                        &mut responses,
                        &mut programs,
                        Some(stop.clone()),
                    );
                    while let Some(event) = stream.try_next().await? {
                        if let AgentEvent::Message(message) = event {
                            host.events.send(message).await?;
                        }
                    }
                }
                input = collect_results(pending, &mut responses)?;
                worker = next_worker;
            }
        }
    }
}
