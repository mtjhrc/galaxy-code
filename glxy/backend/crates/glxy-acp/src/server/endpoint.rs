//! A team keeps this endpoint across transport changes. Only the transport
//! owns the peer. Offline turns still write the normal thread history.
use super::*;
use std::sync::RwLock;
use std::sync::Weak;

#[derive(Clone)]
pub(crate) struct Endpoint {
    peer: Arc<RwLock<Weak<ConnectedClient>>>,
    order: Arc<Mutex<()>>,
    children: Arc<RwLock<HashMap<String, SessionNotification>>>,
}

impl Endpoint {
    pub(super) fn new(client: &Arc<ConnectedClient>) -> Self {
        Self {
            peer: Arc::new(RwLock::new(Arc::downgrade(client))),
            order: Default::default(),
            children: Default::default(),
        }
    }
    pub(super) fn ordering(&self) -> Arc<Mutex<()>> {
        self.order.clone()
    }
    pub(super) fn owns(&self, client: &Arc<ConnectedClient>) -> bool {
        self.peer.read().unwrap().ptr_eq(&Arc::downgrade(client))
    }
    pub(super) fn supports_subagents(&self) -> bool {
        self.peer
            .read()
            .unwrap()
            .upgrade()
            .is_some_and(|p| p.capabilities.subagents.is_some())
    }

    pub(super) fn delegate_running(&self, id: &str) -> bool {
        self.children.read().unwrap().get(id).is_some_and(|notification| {
            matches!(&notification.update, SessionUpdate::SubagentUpdate(update)
                if matches!(update.state.value(), Some(agent_client_protocol::v1::schema::StateUpdate::Running(_))))
        })
    }

    pub(super) fn attached(&self) -> bool {
        self.peer.read().unwrap().strong_count() != 0
    }
    pub(super) fn bind(
        &self,
        client: &Arc<ConnectedClient>,
    ) -> Result<(), agent_client_protocol::Error> {
        let mut current = self.peer.write().unwrap();
        if current.strong_count() != 0 && !current.ptr_eq(&Arc::downgrade(client)) {
            return Err(agent_client_protocol::Error::invalid_request()
                .data("session attached to another client"));
        }
        // Publish the latest child states after replay, before live delivery.
        // Lock order is peer then children, including in send_notification.
        if client.capabilities.subagents.is_some() {
            for update in self.children.read().unwrap().values() {
                client.cx.send_notification(update.clone())?;
            }
        }
        *current = Arc::downgrade(client);
        Ok(())
    }
    pub(crate) fn fs(&self) -> Option<agent_client_protocol::v1::schema::FileSystemCapabilities> {
        self.peer
            .read()
            .unwrap()
            .upgrade()
            .map(|p| p.capabilities.fs.clone())
    }
    pub(crate) fn connection(&self) -> Result<ConnectionTo<Client>, agent_client_protocol::Error> {
        self.peer
            .read()
            .unwrap()
            .upgrade()
            .map(|p| p.cx.clone())
            .ok_or_else(|| {
                agent_client_protocol::Error::invalid_request().data("no attached frontend")
            })
    }
    pub(crate) fn send_notification(
        &self,
        notification: SessionNotification,
    ) -> Result<(), agent_client_protocol::Error> {
        let owner = self.peer.read().unwrap();
        if let SessionUpdate::SubagentUpdate(child) = &notification.update {
            self.children
                .write()
                .unwrap()
                .insert(child.session_id.0.to_string(), notification.clone());
        }
        if let Some(peer) = owner.upgrade() {
            if peer.capabilities.subagents.is_none()
                && matches!(
                    notification.update,
                    SessionUpdate::SubagentUpdate(_) | SessionUpdate::SessionMessage(_)
                )
            {
                return Ok(());
            }
            if let Err(err) = peer.cx.send_notification(notification) {
                debug!(%err,"frontend disconnected during session update");
            }
        }
        Ok(())
    }
}

impl GlxyAcpAgent {
    /// Empty TUI startup threads should disappear when their last client
    /// leaves, unless they own an executor, a turn or a team.
    pub(crate) async fn release_empty_sessions(&self) -> Result<()> {
        let _loading = self.loading.lock().await;
        let candidates = self
            .sessions
            .lock()
            .await
            .iter()
            .filter(|(id, s)| {
                !s.endpoint.attached()
                    && s.broker.as_ref().is_none_or(|b| b.root == **id)
                    && s.endpoint.children.read().unwrap().is_empty()
            })
            .map(|(id, s)| (id.clone(), s.turn.clone(), s.router.upgrade()))
            .collect::<Vec<_>>();
        for (id, turn, router) in candidates {
            let Ok(_turn) = turn.try_lock() else { continue };
            if let Some(router) = router {
                if !router.user_executors().await.is_empty() {
                    continue;
                }
            }
            if self.thread_manager.get_thread(&id).await?.message_count == 0
                && self.thread_manager.children(&id).await?.is_empty()
                && self.thread_manager.delete_thread_if_empty(&id).await?
            {
                self.sessions.lock().await.remove(&id);
            }
        }
        Ok(())
    }
}
