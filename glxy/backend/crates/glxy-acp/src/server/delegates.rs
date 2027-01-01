//! One-shot tasks stay navigable without joining the writable team.
use super::*;
use agent_client_protocol::v1::schema::IdleStateUpdate;
use agent_client_protocol::v1::schema::RunningStateUpdate;
use agent_client_protocol::v1::schema::StateUpdate;
use agent_client_protocol::v1::schema::SubagentSessionCapabilities;
use agent_client_protocol::v1::schema::SubagentUpdate;
use glxy::session::team::Child;

impl Endpoint {
    fn announce_delegate(
        &self,
        child: &Child,
        state: StateUpdate,
    ) -> Result<(), agent_client_protocol::Error> {
        let update = SubagentUpdate::new(child.child.clone())
            .title(child.title.clone())
            .capabilities(SubagentSessionCapabilities::new())
            .state(state);
        self.send_notification(SessionNotification::new(
            child.parent.clone(),
            SessionUpdate::SubagentUpdate(update),
        ))
    }

    pub(super) fn observe_delegates(&self, agent: &Agent, sessions: Arc<SessionManager>) {
        let endpoint = self.clone();
        agent.extension_manager.delegate_observer.get_or_init(|| {
            Arc::new(move |child, id, finished| {
                let endpoint = endpoint.clone();
                let sessions = sessions.clone();
                if let Err(e) = endpoint
                    .announce_delegate(&child, StateUpdate::Running(RunningStateUpdate::new()))
                {
                    warn!(%e, "failed to announce delegate");
                }
                tokio::spawn(async move {
                    finished.cancelled().await;
                    let _order = endpoint.ordering().lock_owned().await;
                    if let Err(e) = endpoint.replay_delegate(&sessions, &child, &id).await {
                        warn!(%e, "failed to publish delegate transcript");
                    }
                });
            })
        });
    }

    pub(super) async fn replay_delegate(
        &self,
        sessions: &SessionManager,
        child: &Child,
        id: &str,
    ) -> anyhow::Result<()> {
        let transcript = async {
            if self.supports_subagents() {
                let session = sessions.get_session(id, true).await?;
                let conversation = session
                    .conversation
                    .ok_or_else(|| anyhow::anyhow!("Missing delegate transcript for {id}"))?;
                GlxyAcpAgent::replay_messages(
                    self,
                    &child.child,
                    conversation.messages(),
                    &HashMap::new(),
                    true,
                )?;
            }
            anyhow::Ok(())
        }
        .await;
        // End the turn after the final text chunk so the TUI flushes its stream,
        // even if the transcript could only be partially delivered.
        self.announce_delegate(child, StateUpdate::Idle(IdleStateUpdate::new()))?;
        transcript
    }
}
