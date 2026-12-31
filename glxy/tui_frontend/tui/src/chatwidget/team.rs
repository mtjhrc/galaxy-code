use super::*;
use glxy_sdk::custom_requests::MessageMode;

impl ChatWidget {
    pub(crate) fn set_agent_recipient(
        &mut self,
        recipient: Option<ThreadId>,
        label: Option<String>,
    ) {
        self.agent_recipient = recipient;
        self.set_active_agent_label(label);
    }

    pub(crate) fn picker_index(&self, id: &'static str) -> Option<usize> {
        self.bottom_pane.selected_index_for_active_view(id)
    }

    pub(crate) fn refresh_picker(&mut self, id: &'static str, params: SelectionViewParams) {
        self.bottom_pane
            .replace_selection_view_if_active(id, params);
    }

    pub(crate) fn finish_team_replay(&mut self) {
        if !self.agent_turn_running {
            self.flush_answer_stream_with_separator();
        }
    }

    pub(super) fn direct_message(
        &mut self,
        recipient: ThreadId,
        input: UserMessage,
        mode: MessageMode,
    ) {
        if !input.local_images.is_empty() || !input.remote_image_urls.is_empty() {
            self.set_remote_image_urls(input.remote_image_urls);
            self.bottom_pane.set_composer_text_with_mention_bindings(
                input.text,
                input.text_elements,
                input.local_images.into_iter().map(|img| img.path).collect(),
                input.mention_bindings,
            );
            self.add_error_message("Agent messages currently support text only.".into());
            return;
        }
        // The server echoes the durable user message once it accepts delivery.
        self.app_event_tx.send(AppEvent::MessageAgent {
            recipient,
            text: input.text,
            mode,
        });
    }

    pub(super) fn team_activity(&mut self, update: acp::SubagentUpdate, replay: bool) {
        match update.state.value() {
            Some(acp::StateUpdate::Running(_) | acp::StateUpdate::RequiresAction(_)) => {
                if !self.agent_turn_running {
                    self.on_task_started();
                }
                if matches!(
                    update.state.value(),
                    Some(acp::StateUpdate::RequiresAction(_))
                ) {
                    self.set_status_header("Needs input".into());
                } else {
                    self.set_status_header("Working".into());
                }
            }
            Some(acp::StateUpdate::Idle(idle)) => {
                if self.agent_turn_running {
                    self.on_task_complete(None, replay);
                } else {
                    self.flush_answer_stream_with_separator();
                }
                match &idle.stop_reason {
                    Some(acp::IdleStopReason::Error(reason)) => {
                        let detail = reason.error.as_ref().map(|e| e.message.to_string());
                        self.add_error_message(
                            detail.unwrap_or_else(|| "Agent turn failed.".into()),
                        );
                    }
                    Some(acp::IdleStopReason::Cancelled) => {
                        self.add_info_message("Agent turn cancelled.".into(), None)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn peer_message(&mut self, message: acp::SessionMessage) {
        let Some(blocks) = message.content.value() else {
            return;
        };
        let name = |id: &acp::SessionId| {
            ThreadId::from_string(&id.0)
                .ok()
                .and_then(|id| self.collab_agent_metadata.get(&id))
                .and_then(|m| m.agent_nickname.clone())
                .unwrap_or_else(|| id.to_string())
        };
        let (Some(from), Some(to)) = (
            message.sender_session_id.value(),
            message.recipient_session_id.value(),
        ) else {
            return;
        };
        let header = format!("{} → {}", name(from), name(to));
        self.flush_answer_stream_with_separator();
        self.flush_active_cell();
        let mut lines = vec![Line::from(header.magenta().bold())];
        for block in blocks {
            if let acp::ContentBlock::Text(text) = block {
                lines.extend(
                    text.text
                        .lines()
                        .map(|line| Line::from(vec!["│ ".dim(), line.to_owned().into()])),
                );
            }
        }
        self.add_plain_history_lines(lines);
    }
}
