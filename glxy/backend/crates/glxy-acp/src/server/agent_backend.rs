//! Server-side delivery boundary. The owner of a session chooses its runtime.
//! An ACP process can later implement this without changing client routing.
use super::*;
use anyhow::Context;
use tokio_util::sync::DropGuard;

/// A single agent's turn driver. The broker owns serialization, identity,
/// transcript routing and the mailbox. Readiness must precede claiming mail.
#[async_trait::async_trait]
pub(super) trait AgentBackend: Send + Sync {
    async fn ready(&self, id: &str) -> Result<()>;
    async fn deliver(&self, id: &str, input: Message) -> Result<StopReason>;
    fn bind_scripts(
        self: Arc<Self>,
        id: SessionId,
        agent: &Arc<Agent>,
        turn: Arc<Mutex<()>>,
        activity: Option<Arc<activity::Activity>>,
    ) -> DropGuard;
}

pub(super) struct Native {
    pub server: std::sync::Weak<GlxyAcpAgent>,
    pub cx: crate::server::Endpoint,
}

#[async_trait::async_trait]
impl AgentBackend for Native {
    async fn ready(&self, id: &str) -> Result<()> {
        let server = self
            .server
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("session server closed"))?;
        server.get_session_agent(id, None).await?;
        Ok(())
    }

    async fn deliver(&self, id: &str, input: Message) -> Result<StopReason> {
        let server = self
            .server
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("session server closed"))?;
        Ok(server
            .run_turn(&self.cx, SessionId::new(id.to_owned()), input)
            .await?
            .stop_reason)
    }

    fn bind_scripts(
        self: Arc<Self>,
        id: SessionId,
        agent: &Arc<Agent>,
        turn: Arc<Mutex<()>>,
        activity: Option<Arc<activity::Activity>>,
    ) -> DropGuard {
        let stop = CancellationToken::new();
        let guard = stop.clone().drop_guard();
        let (turn_tx, mut turns) = tokio::sync::mpsc::channel(64);
        let (event_tx, mut events) = tokio::sync::mpsc::channel(8);
        agent.bind_scripts(turn_tx, event_tx, stop.clone());
        let backend = self.clone();
        let thread = id.0.to_string();
        let live = stop.clone();
        tokio::spawn(async move {
            while let Some((task, input)) = turns.recv().await {
                let _guard = tokio::select! {
                    biased;
                    _ = live.cancelled() => return,
                    _ = task.cancelled() => continue,
                    guard = turn.lock() => guard,
                };
                if let Err(error) = broker::deliver(
                    &backend.cx,
                    &thread,
                    activity.as_ref().map(|a| &a.member),
                    backend.as_ref(),
                    input,
                )
                .await
                {
                    warn!(%thread, %error, "background code delivery failed");
                }
            }
        });
        let owner = Arc::downgrade(agent);
        tokio::spawn(async move {
            while let Some(message) = events.recv().await {
                let result: Result<()> = async {
                    let server = self.server.upgrade().context("session server closed")?;
                    let agent = owner.upgrade().context("script agent closed")?;
                    let mut sessions = server.sessions.lock().await;
                    let session = sessions
                        .get_mut(id.0.as_ref())
                        .context("script session closed")?;
                    anyhow::ensure!(!stop.is_cancelled(), "script session closed");
                    for content in &message.content {
                        server
                            .handle_message_content(content, &id, &agent, session, &self.cx)
                            .await?;
                    }
                    Ok(())
                }
                .await;
                if let Err(error) = result {
                    warn!(%error, "background tool event delivery failed");
                    stop.cancel();
                    break;
                }
            }
        });
        guard
    }
}
