//! ACP ownership, activity and local navigation. Selecting a child never
//! attaches a new runtime or reissues session/load.
use super::*;
use agent_client_protocol::v1::schema::ContentBlock;
use agent_client_protocol::v1::schema::SessionNotification;
use agent_client_protocol::v1::schema::SessionUpdate;
use agent_client_protocol::v1::schema::StateUpdate;
use agent_client_protocol::v1::schema::TextContent;
use glxy_sdk::custom_requests::AgentMessageRequest;
use glxy_sdk::custom_requests::MessageMode;
use ratatui::style::Stylize;

const PICKER: &str = "team";
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
enum Activity {
    #[default]
    Idle,
    Running,
    Stopped,
    NeedsInput,
    Unknown,
}
#[derive(Debug, Default)]
pub(super) struct Member {
    parent: Option<ThreadId>,
    activity: Activity,
    writable: bool,
    pub(super) cancel: bool,
    pub(super) unread: usize,
    failed: Vec<String>,
}

impl Member {
    pub(super) fn busy(&self) -> bool {
        matches!(self.activity, Activity::Running | Activity::NeedsInput)
    }
}

impl App {
    pub(super) async fn team_update(
        &mut self,
        parent: ThreadId,
        notification: SessionNotification,
    ) -> Result<()> {
        let SessionUpdate::SubagentUpdate(update) = &notification.update else {
            unreachable!()
        };
        let child = ThreadId::from_string(&update.session_id.0)?;
        if !self.agent_navigation.team.contains_key(&parent)
            || Some(child) == self.primary_thread_id
        {
            color_eyre::eyre::bail!("unexpected agent association {parent} → {child}");
        }
        let existing = self.agent_navigation.get(&child);
        let title = if update.title.is_undefined() {
            existing.and_then(|e| e.agent_nickname.clone())
        } else {
            update.title.value().cloned()
        };
        let member = self
            .agent_navigation
            .team
            .entry(child)
            .or_insert_with(|| Member {
                parent: Some(parent),
                activity: Activity::Unknown,
                ..Default::default()
            });
        if member.parent != Some(parent) {
            color_eyre::eyre::bail!("conflicting parents for {child}");
        }
        if !update.capabilities.is_undefined() {
            let caps = update.capabilities.value();
            member.cancel = caps.is_some_and(|c| c.cancel.is_some());
            member.writable = caps
                .and_then(|c| c.meta.as_ref())
                .and_then(|m| m.get("glxy/agentMessage"))
                .and_then(serde_json::Value::as_u64)
                == Some(1);
        }
        if !update.state.is_undefined() {
            let previous = member.busy();
            member.activity = match update.state.value() {
                Some(StateUpdate::Running(_)) => Activity::Running,
                Some(StateUpdate::Idle(_))
                    if !member.writable
                        && !member.cancel
                        && update.capabilities.value().is_some() =>
                {
                    Activity::Stopped
                }
                Some(StateUpdate::Idle(_)) => Activity::Idle,
                Some(StateUpdate::RequiresAction(_)) => Activity::NeedsInput,
                _ => Activity::Unknown,
            };
            if previous
                && matches!(member.activity, Activity::Idle | Activity::Stopped)
                && self.active_thread_id != Some(child)
            {
                member.unread += 1;
            }
        }
        if !self.thread_event_channels.contains_key(&child) {
            let mut session = self
                .primary_session_configured
                .clone()
                .ok_or_else(|| color_eyre::eyre::eyre!("missing root session"))?;
            session.thread_id = child;
            session.thread_name = title.clone();
            session.forked_from_id = None;
            if let Some(cwd) = update.cwd.value() {
                session.cwd = cwd.clone();
            }
            self.ensure_thread_channel(child)
                .store
                .lock()
                .await
                .set_session(session, vec![]);
        }
        self.upsert_agent_picker_thread(child, title, None, false);
        self.refresh_picker();
        self.enqueue_session_notification(child, notification).await
    }

    pub(super) fn primary_activity(&mut self, event: &TurnLifecycleEvent) {
        if let Some(root) = self.primary_thread_id {
            let member = self.agent_navigation.team.entry(root).or_default();
            member.activity = match event {
                TurnLifecycleEvent::Started(_) => Activity::Running,
                TurnLifecycleEvent::Completed(_) => {
                    if self.active_thread_id != Some(root) {
                        member.unread += 1;
                    }
                    Activity::Idle
                }
            };
            self.sync_active_agent_label();
            self.refresh_picker();
        }
    }

    pub(super) fn update_team_footer(&mut self, label: Option<String>) {
        let team = &self.agent_navigation.team;
        let active = self.current_displayed_thread_id();
        let child = active.filter(|id| Some(*id) != self.primary_thread_id);
        let member = child.and_then(|id| team.get(&id));
        let unread: usize = team.values().map(|m| m.unread).sum();
        let mut label = label;
        if let Some(label) = label.as_mut() {
            if let Some(m) = member {
                if !m.writable {
                    label.push_str(" · read only");
                } else if m.busy() {
                    label.push_str(" · Enter steer · Tab queue");
                }
            }
            if unread > 0 {
                label.push_str(&format!(" · {unread} new"));
            }
        }
        self.chat_widget.set_agent_recipient(child, label);
    }

    fn picker(&self, selected: Option<usize>) -> SelectionViewParams {
        let mut active = None;
        let mut running = 0;
        let mut idle = 0;
        let mut stopped = 0;
        let items = self
            .agent_navigation
            .ordered_threads()
            .into_iter()
            .enumerate()
            .map(|(index, (id, _))| {
                let current = Some(id) == self.active_thread_id;
                if current {
                    active = Some(index);
                }
                let member = self.agent_navigation.team.get(&id);
                let (dot, status) = match member.map(|m| m.activity) {
                    Some(Activity::Running) => {
                        running += 1;
                        ("● ".green(), "Running")
                    }
                    Some(Activity::Idle) => {
                        idle += 1;
                        ("○ ".dim(), "Idle")
                    }
                    Some(Activity::Stopped) => {
                        stopped += 1;
                        ("■ ".dim(), "Stopped")
                    }
                    Some(Activity::NeedsInput) => ("! ".cyan(), "Needs input"),
                    Some(Activity::Unknown) | None => ("? ".dim(), "Unknown"),
                };
                let mut description = status.to_owned();
                if let Some(m) = member {
                    if m.unread > 0 {
                        description.push_str(&format!(" · {} new", m.unread));
                    }
                    if !m.failed.is_empty() {
                        description.push_str(" · send failed");
                    }
                    if let Some(parent) = m.parent.filter(|p| Some(*p) != self.primary_thread_id) {
                        description.push_str(&format!(" · ↳ {}", self.thread_label(parent)));
                    }
                }
                SelectionItem {
                    name: self.thread_label(id),
                    name_prefix_spans: vec![dot],
                    description: Some(description),
                    is_current: current,
                    actions: vec![Box::new(move |tx| tx.send(AppEvent::SelectAgentThread(id)))],
                    dismiss_on_select: true,
                    ..Default::default()
                }
            })
            .collect();
        let mut title = format!("Agents · {running} running · {idle} idle");
        if stopped > 0 {
            title.push_str(&format!(" · {stopped} stopped"));
        }
        SelectionViewParams {
            view_id: Some(PICKER),
            title: Some(title),
            subtitle: Some(AgentNavigationState::picker_subtitle()),
            footer_hint: Some(standard_popup_hint_line()),
            items,
            initial_selected_idx: selected.or(active),
            ..Default::default()
        }
    }
    pub(super) fn open_agent_picker(&mut self) {
        if self.agent_navigation.is_empty() {
            self.chat_widget
                .add_info_message("Waiting for the session.".into(), None);
            return;
        }
        self.chat_widget.show_selection_view(self.picker(None));
    }
    fn refresh_picker(&mut self) {
        if let Some(index) = self.chat_widget.picker_index(PICKER) {
            self.chat_widget
                .refresh_picker(PICKER, self.picker(Some(index)));
        }
    }

    pub(super) fn message_agent(
        &mut self,
        session: &AcpSession,
        recipient: ThreadId,
        text: String,
        mode: MessageMode,
    ) {
        let Some(root) = self.primary_thread_id else {
            self.message_failed(recipient, text, "No active session".into());
            return;
        };
        if !session.request_handle().supports_agent_messages()
            || !self
                .agent_navigation
                .team
                .get(&recipient)
                .is_some_and(|m| m.writable)
        {
            self.message_failed(recipient, text, "Agent is read only".into());
            return;
        }
        let request = AgentMessageRequest {
            session_id: root.to_string(),
            recipient_session_id: recipient.to_string(),
            client_message_id: uuid::Uuid::new_v4().to_string(),
            mode,
            content: vec![ContentBlock::Text(TextContent::new(text.clone()))],
        };
        let handle = session.request_handle();
        let tx = self.app_event_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = handle.send_request(request).await {
                tx.send(AppEvent::AgentMessageFailed {
                    recipient,
                    text,
                    error: e.to_string(),
                });
            }
        });
    }

    pub(super) fn message_failed(&mut self, recipient: ThreadId, text: String, error: String) {
        let label = self.thread_label(recipient);
        self.chat_widget
            .add_error_message(format!("Message to {label} failed. {error}"));
        if let Some(m) = self.agent_navigation.team.get_mut(&recipient) {
            m.failed.push(text);
            if self.active_thread_id == Some(recipient) {
                self.restore_failed(recipient);
            } else {
                self.refresh_picker();
            }
        }
    }

    pub(super) fn restore_failed(&mut self, id: ThreadId) {
        if let Some(member) = self.agent_navigation.team.get_mut(&id)
            && !member.failed.is_empty()
        {
            let mut drafts = std::mem::take(&mut member.failed);
            let current = self.chat_widget.composer_text_with_pending();
            if !current.is_empty() {
                drafts.push(current);
            }
            self.chat_widget
                .set_composer_text(drafts.join("\n"), vec![], vec![]);
        }
    }
}
