//! One session-server broker per attached root. ACP clients see the same tree
//! and inbox events regardless of how individual turns are executed.
use super::*;
use agent_client_protocol::v1::schema::ErrorStopReason;
use agent_client_protocol::v1::schema::IdleStateUpdate;
use agent_client_protocol::v1::schema::IdleStopReason;
use agent_client_protocol::v1::schema::MessageId;
use agent_client_protocol::v1::schema::RunningStateUpdate;
use agent_client_protocol::v1::schema::SessionCancelCapabilities;
use agent_client_protocol::v1::schema::SessionMessage;
use agent_client_protocol::v1::schema::StateUpdate;
use agent_client_protocol::v1::schema::SubagentSessionCapabilities;
use agent_client_protocol::v1::schema::SubagentUpdate;
use anyhow::ensure;
use anyhow::Context;
use glxy::session::team::Boundary;
use glxy::session::team::Child;
use glxy::session::team::Delivery;
use glxy::session::team::Mail;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::Weak;

pub(super) fn internal(e: impl std::fmt::Display) -> agent_client_protocol::Error {
    agent_client_protocol::Error::internal_error().data(e.to_string())
}
pub(super) fn metadata() -> Meta {
    Meta::from_iter([("glxy/agentMessage".into(), 1.into())])
}

pub(super) fn announce(
    cx: &crate::server::Endpoint,
    member: &Child,
    state: Option<StateUpdate>,
) -> Result<(), agent_client_protocol::Error> {
    let mut update = SubagentUpdate::new(member.child.clone()).title(member.title.clone());
    if let Some(state) = state {
        update = update.state(state).capabilities(
            SubagentSessionCapabilities::new()
                .cancel(SessionCancelCapabilities::new())
                .meta(metadata()),
        );
    }
    cx.send_notification(SessionNotification::new(
        member.parent.clone(),
        SessionUpdate::SubagentUpdate(update),
    ))
}

pub(super) fn notify_mail(
    cx: &crate::server::Endpoint,
    id: &str,
    mail: &Mail,
) -> Result<(), agent_client_protocol::Error> {
    let content = ContentBlock::Text(TextContent::new(mail.body.clone()));
    let update = if mail.sender.is_empty() {
        SessionUpdate::UserMessageChunk(
            ContentChunk::new(content).message_id(MessageId::new(mail.incoming())),
        )
    } else {
        let message = if id == mail.sender {
            SessionMessage::new(mail.outgoing())
                .recipient_message_id(MessageId::new(mail.incoming()))
        } else {
            SessionMessage::new(mail.incoming()).sender_message_id(MessageId::new(mail.outgoing()))
        };
        SessionUpdate::SessionMessage(
            message
                .sender_session_id(SessionId::new(mail.sender.clone()))
                .recipient_session_id(SessionId::new(mail.recipient.clone()))
                .content(vec![content]),
        )
    };
    cx.send_notification(SessionNotification::new(id.to_owned(), update))
}

pub(crate) struct Broker {
    pub(crate) root: String,
    server: Weak<GlxyAcpAgent>,
    endpoint: Endpoint,
    budget: AtomicUsize,
    dispatch: Mutex<()>,
}

impl GlxyAcpAgent {
    pub(super) fn new_broker(
        self: &Arc<Self>,
        client: &Arc<ConnectedClient>,
        endpoint: &Endpoint,
        root: &str,
    ) -> Option<Arc<Broker>> {
        client.capabilities.subagents.as_ref()?;
        Some(Arc::new(Broker {
            root: root.into(),
            server: Arc::downgrade(self),
            endpoint: endpoint.clone(),
            budget: AtomicUsize::new(64),
            dispatch: Mutex::new(()),
        }))
    }
    pub(super) async fn turn_state(
        &self,
        id: &str,
    ) -> Result<(Arc<Mutex<()>>, Option<Arc<Broker>>), agent_client_protocol::Error> {
        self.sessions
            .lock()
            .await
            .get(id)
            .map(|s| (s.turn.clone(), s.broker.clone()))
            .ok_or_else(|| SessionError::session_not_found(id.to_string()).into())
    }
    pub(super) async fn resume_team(&self, root: &str) -> Result<(), agent_client_protocol::Error> {
        let (_, Some(team)) = self.turn_state(root).await? else {
            return Ok(());
        };
        let _guard = team.dispatch.lock().await;
        let members = self.thread_manager.children(root).await.map_err(internal)?;
        for member in &members {
            let thread = self
                .thread_manager
                .get_thread(&member.child)
                .await
                .map_err(internal)?;
            if let Some(sid) = thread.current_session_id {
                let session = self
                    .session_manager
                    .get_session(&sid, false)
                    .await
                    .map_err(internal)?;
                team.attach(self, member, session).await?;
            }
        }
        for member in members {
            team.wake(&member.child)?;
        }
        team.wake(root)
    }
}

impl Broker {
    async fn server(self: &Arc<Self>) -> Result<Arc<GlxyAcpAgent>> {
        let server = self.server.upgrade().context("session server closed")?;
        let (_, team) = server.turn_state(&self.root).await?;
        ensure!(team.is_some_and(|t| Arc::ptr_eq(&t, self)), "team detached");
        Ok(server)
    }
    pub(super) async fn root_router(
        self: &Arc<Self>,
    ) -> Result<Arc<crate::tool_router::ToolRouter>> {
        Ok(self.server().await?.session_router(&self.root).await?)
    }
    pub(super) fn reset_budget(&self) {
        self.budget.store(64, Ordering::Relaxed)
    }
    fn charge(&self) -> Result<()> {
        self.budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .map_err(|_| anyhow::anyhow!("team exchange limit reached, wait for user input"))?;
        Ok(())
    }

    pub(crate) async fn peers(self: &Arc<Self>, caller: &str) -> Result<serde_json::Value> {
        let server = self.server().await?;
        let children = server.thread_manager.children(&self.root).await?;
        let sessions = server.sessions.lock().await;
        let mut peers = vec![];
        for (id, title, parent) in std::iter::once((&self.root, "Main", None)).chain(
            children
                .iter()
                .map(|c| (&c.child, c.title.as_str(), Some(&c.parent))),
        ) {
            if let Some(s) = sessions.get(id) {
                peers.push(serde_json::json!({"id":id,"title":title,"parent":parent,"running":s.cancel_token.is_some()}));
            }
        }
        Ok(serde_json::json!({"self":caller,"agents":peers}))
    }

    async fn attach(
        self: &Arc<Self>,
        server: &GlxyAcpAgent,
        member: &Child,
        session: Session,
    ) -> Result<(), agent_client_protocol::Error> {
        let (tx, rx) = tokio::sync::watch::channel(None);
        server.sessions.lock().await.insert(
            member.child.clone(),
            GlxyAcpSession {
                endpoint: self.endpoint.clone(),
                activity: Some(Arc::new(activity::Activity::new(
                    member.clone(),
                    self.endpoint.clone(),
                ))),
                scripts: None,
                backend: Arc::new(agent_backend::Native {
                    server: self.server.clone(),
                    cx: self.endpoint.clone(),
                }),
                broker: Some(self.clone()),
                turn: Default::default(),
                router: Default::default(),
                agent: AgentHandle::Loading(rx),
                internal_session_id: session.id.clone(),
                tool_calls: HashMap::new(),
                cancel_token: None,
                pending_working_dir: None,
            },
        );
        announce(
            &self.endpoint,
            member,
            Some(StateUpdate::Idle(IdleStateUpdate::new())),
        )?;
        server.spawn_agent_setup(
            &self.endpoint,
            tx,
            AgentSetupRequest {
                session_id: SessionId::new(member.child.clone()),
                glxy_session: session,
                mcp_servers: vec![],
                resolved_provider: None,
            },
        );
        Ok(())
    }

    pub(crate) async fn spawn(
        self: &Arc<Self>,
        caller: &str,
        title: &str,
        instructions: &str,
    ) -> Result<String> {
        ensure!(
            !title.trim().is_empty()
                && title.len() <= 128
                && !instructions.trim().is_empty()
                && instructions.len() <= 65536,
            "invalid title or instructions"
        );
        let _guard = self.dispatch.lock().await;
        let server = self.server().await?;
        self.charge()?;
        let sid = server.internal_session_id(caller).await?;
        let parent = server.session_manager.get_session(&sid, false).await?;
        let provider = server
            .get_session_agent(caller, None)
            .await?
            .provider()
            .await?;
        let child = server
            .thread_manager
            .create_child(&self.root, caller, title)
            .await?;
        let session = server
            .session_manager
            .create_session(parent.working_dir, title.into(), SessionType::SubAgent)
            .await?;
        server
            .session_manager
            .update(&session.id)
            .thread_id(Some(child.child.clone()))
            .provider_name(provider.get_name())
            .model_config(provider.get_model_config())
            .apply()
            .await?;
        let session = server
            .session_manager
            .get_session(&session.id, false)
            .await?;
        self.attach(&server, &child, session).await?;
        self.enqueue(
            &server,
            caller,
            &child.child,
            &child.child,
            instructions,
            MessageMode::Queue,
        )
        .await?;
        Ok(child.child)
    }

    pub(crate) async fn send(
        self: &Arc<Self>,
        caller: &str,
        to: &str,
        body: &str,
        mode: MessageMode,
    ) -> Result<String> {
        let _guard = self.dispatch.lock().await;
        let server = self.server().await?;
        self.charge()?;
        self.enqueue(
            &server,
            caller,
            to,
            &uuid::Uuid::now_v7().to_string(),
            body,
            mode,
        )
        .await
    }
    pub(super) async fn user_message(
        self: &Arc<Self>,
        req: AgentMessageRequest,
    ) -> Result<AgentMessageResponse> {
        let _guard = self.dispatch.lock().await;
        let server = self.server().await?;
        ensure!(
            req.recipient_session_id != self.root,
            "use session/prompt for Main"
        );
        let [ContentBlock::Text(text)] = req.content.as_slice() else {
            anyhow::bail!("expected a single text block")
        };
        let id = self
            .enqueue(
                &server,
                "",
                &req.recipient_session_id,
                &req.client_message_id,
                &text.text,
                req.mode,
            )
            .await?;
        self.reset_budget();
        Ok(AgentMessageResponse {
            message_id: id,
            status: "queued".into(),
        })
    }

    async fn enqueue(
        self: &Arc<Self>,
        server: &GlxyAcpAgent,
        from: &str,
        to: &str,
        request: &str,
        body: &str,
        mode: MessageMode,
    ) -> Result<String> {
        let (_, team) = server.turn_state(to).await?;
        ensure!(
            team.is_some_and(|t| Arc::ptr_eq(&t, self)),
            "recipient unavailable"
        );
        if let Some(session) = server.sessions.lock().await.get(to) {
            if let AgentHandle::Loading(rx) = &session.agent {
                if let Some(Err(error)) = rx.borrow().as_ref() {
                    anyhow::bail!("recipient unavailable: {error}");
                }
            }
        }
        let (mail, new) = server
            .thread_manager
            .enqueue(
                &self.root,
                from,
                to,
                request,
                body,
                match mode {
                    MessageMode::Queue => Delivery::Queue,
                    MessageMode::Steer => Delivery::Steer,
                },
            )
            .await?;
        if new {
            if !from.is_empty() {
                notify_mail(&self.endpoint, from, &mail)?;
            }
            notify_mail(&self.endpoint, to, &mail)?;
        }
        self.wake(to)?;
        Ok(mail.incoming())
    }

    fn wake(self: &Arc<Self>, id: &str) -> Result<(), agent_client_protocol::Error> {
        let team = self.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            if let Err(e) = team.drain(&id).await {
                warn!(%id,%e,"agent inbox stopped");
            }
        });
        Ok(())
    }
    async fn drain(self: &Arc<Self>, id: &str) -> Result<()> {
        let server = self.server().await?;
        let (turn, _) = server.turn_state(id).await?;
        let _guard = turn.lock().await;
        let member = server
            .thread_manager
            .children(&self.root)
            .await?
            .into_iter()
            .find(|m| m.child == id);
        let backend = server
            .sessions
            .lock()
            .await
            .get(id)
            .context("recipient detached")?
            .backend
            .clone();
        loop {
            self.server().await?;
            if let Err(e) = backend.ready(id).await {
                if let Some(m) = &member {
                    let reason = ErrorStopReason::new()
                        .error(SessionError::internal_error().data(e.to_string()));
                    let update = SubagentUpdate::new(m.child.clone())
                        .state(StateUpdate::Idle(
                            IdleStateUpdate::new().stop_reason(IdleStopReason::Error(reason)),
                        ))
                        .capabilities(SubagentSessionCapabilities::new());
                    self.endpoint.send_notification(SessionNotification::new(
                        m.parent.clone(),
                        SessionUpdate::SubagentUpdate(update),
                    ))?;
                }
                return Err(e);
            }
            let Some(mail) = server
                .thread_manager
                .claim_mail(id, Boundary::BetweenTurns)
                .await?
            else {
                break;
            };
            let result = deliver(
                &self.endpoint,
                id,
                member.as_ref(),
                backend.as_ref(),
                mail.input(),
            )
            .await;
            if let Err(e) = result {
                warn!(%id,%e,"agent delivery failed");
            }
        }
        Ok(())
    }
}

impl GlxyAcpAgent {
    pub(super) async fn detach_team(&self, root: &str) {
        let broker = self
            .sessions
            .lock()
            .await
            .get(root)
            .and_then(|s| s.broker.clone());
        let mut turns = vec![];
        {
            let _gate = match &broker {
                Some(b) => Some(b.dispatch.lock().await),
                None => None,
            };
            self.sessions.lock().await.retain(|id, s| {
                if id == root || s.broker.as_ref().is_some_and(|b| b.root == root) {
                    if let Some(token) = &s.cancel_token {
                        token.cancel();
                    }
                    turns.push(s.turn.clone());
                    return false;
                }
                true
            });
        }
        for turn in turns {
            drop(turn.lock().await);
        }
    }
}

/// Serialize state transitions for turns initiated by mail or Python workers.
pub(super) async fn deliver(
    endpoint: &Endpoint,
    id: &str,
    member: Option<&Child>,
    backend: &dyn agent_backend::AgentBackend,
    input: Message,
) -> Result<()> {
    // Mail can wake the root without a client session/prompt.
    let publish_state = |state: StateUpdate| {
        if let Some(m) = member {
            return announce(endpoint, m, Some(state));
        }
        let meta = Meta::from_iter([(
            "glxy/mailTurn".into(),
            serde_json::to_value(state).map_err(internal)?,
        )]);
        endpoint.send_notification(SessionNotification::new(
            id.to_owned(),
            SessionUpdate::SessionInfoUpdate(
                agent_client_protocol::v1::schema::SessionInfoUpdate::new().meta(meta),
            ),
        ))
    };
    publish_state(StateUpdate::Running(RunningStateUpdate::new()))?;
    let result = backend.deliver(id, input).await;
    let reason = match &result {
        Ok(StopReason::Cancelled) => IdleStopReason::Cancelled,
        Ok(StopReason::EndTurn) => IdleStopReason::EndTurn,
        Ok(other) => anyhow::bail!("unexpected native stop reason {other:?}"),
        Err(e) => IdleStopReason::Error(
            ErrorStopReason::new().error(SessionError::internal_error().data(e.to_string())),
        ),
    };
    publish_state(StateUpdate::Idle(
        IdleStateUpdate::new().stop_reason(reason),
    ))?;
    result.map(|_| ())
}
