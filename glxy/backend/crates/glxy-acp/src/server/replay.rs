use super::*;
impl GlxyAcpAgent {
    pub(super) async fn replay(
        &self,
        client: &ConnectedClient,
        cx: &Endpoint,
        thread_id: &str,
        mail: &HashMap<String, &glxy::session::team::Mail>,
    ) -> Result<HashMap<String, TrackedToolCall>, agent_client_protocol::Error> {
        // ── REPLAY MESSAGES FIRST ──
        // Stream the thread's human-visible message history back to the client
        // immediately, before the slow agent/provider/extension setup. The
        // replay only needs the thread_manager (SQLite reads) so the UI gets
        // messages while the agent is still booting.
        let thread_messages = self
            .thread_manager
            .list_messages(thread_id)
            .await
            .map_err(|e| {
                agent_client_protocol::Error::internal_error()
                    .data(format!("Failed to load thread messages: {}", e))
            })?;

        Self::replay_messages(
            cx,
            thread_id,
            &thread_messages,
            mail,
            client.capabilities.subagents.is_some(),
        )
    }

    pub(super) fn replay_messages(
        cx: &Endpoint,
        thread_id: &str,
        messages: &[Message],
        mail: &HashMap<String, &glxy::session::team::Mail>,
        supports_subagents: bool,
    ) -> Result<HashMap<String, TrackedToolCall>, agent_client_protocol::Error> {
        let session_id = SessionId::new(thread_id.to_owned());
        // Lightweight tool call map for the replay loop — we only need it so
        // that handle_tool_response can extract file locations from the
        // matching request. No GlxyAcpSession required.
        let mut replay_tool_calls = HashMap::<String, TrackedToolCall>::new();

        for message in messages {
            if let Some(mail) = message.id.as_ref().and_then(|id| mail.get(id)) {
                if supports_subagents {
                    broker::notify_mail(cx, thread_id, mail)?;
                }
                continue;
            }
            if !message.metadata.user_visible {
                continue;
            }

            let send_block = |block| {
                let chunk = ContentChunk::new(block);
                let update = match message.role {
                    Role::User => SessionUpdate::UserMessageChunk(chunk),
                    Role::Assistant => SessionUpdate::AgentMessageChunk(chunk),
                };
                cx.send_notification(SessionNotification::new(session_id.clone(), update))
            };
            for content_item in &message.content {
                match content_item {
                    MessageContent::Image(image) => send_block(ContentBlock::Image(
                        ImageContent::new(image.data.clone(), image.mime_type.clone()),
                    ))?,
                    MessageContent::Text(text) => {
                        send_block(ContentBlock::Text(TextContent::new(text.text.clone())))?
                    }
                    MessageContent::ToolRequest(tool_request) => {
                        // Replay-only: emit the ToolCall notification and
                        // stash the request for location extraction, but
                        // don't require a full GlxyAcpSession.
                        replay_tool_calls.insert(
                            tool_request.id.clone(),
                            TrackedToolCall {
                                request: tool_request.clone(),
                                started_at: std::time::Instant::now(),
                            },
                        );

                        let tool_name = match &tool_request.tool_call {
                            Ok(tool_call) => tool_call.name.to_string(),
                            Err(_) => "error".to_string(),
                        };

                        cx.send_notification(SessionNotification::new(
                            session_id.clone(),
                            SessionUpdate::ToolCall(
                                ToolCall::new(
                                    ToolCallId::new(tool_request.id.clone()),
                                    format_tool_name(&tool_name),
                                )
                                .status(ToolCallStatus::Pending),
                            ),
                        ))?;
                    }
                    MessageContent::ToolResponse(tool_response) => {
                        // Replay-only: emit the ToolCallUpdate notification,
                        // using the stashed replay_tool_requests for location
                        // extraction.
                        let status = match &tool_response.tool_result {
                            Ok(result) if result.is_error == Some(true) => ToolCallStatus::Failed,
                            Ok(_) => ToolCallStatus::Completed,
                            Err(_) => ToolCallStatus::Failed,
                        };

                        let mut fields = ToolCallUpdateFields::new().status(status);
                        if !tool_response
                            .tool_result
                            .as_ref()
                            .is_ok_and(|r| r.is_acp_aware())
                        {
                            let content = build_tool_call_content(&tool_response.tool_result);
                            fields = fields.content(content);

                            let locations = extract_locations_from_meta(tool_response)
                                .unwrap_or_else(|| {
                                    if let Some(tracked) = replay_tool_calls.get(&tool_response.id)
                                    {
                                        extract_tool_locations(&tracked.request, tool_response)
                                    } else {
                                        Vec::new()
                                    }
                                });
                            if !locations.is_empty() {
                                fields = fields.locations(locations);
                            }
                        }

                        // Include duration from the stored ToolResponse so the
                        // frontend can display it on session restore.
                        let mut update =
                            ToolCallUpdate::new(ToolCallId::new(tool_response.id.clone()), fields);
                        if let Some(ms) = tool_response.duration_ms {
                            let mut meta = serde_json::Map::new();
                            meta.insert(
                                "durationMs".to_string(),
                                serde_json::Value::Number(ms.into()),
                            );
                            update = update.meta(meta);
                        }
                        cx.send_notification(SessionNotification::new(
                            session_id.clone(),
                            SessionUpdate::ToolCallUpdate(update),
                        ))?;
                    }
                    MessageContent::Thinking(thinking) => {
                        cx.send_notification(SessionNotification::new(
                            session_id.clone(),
                            SessionUpdate::AgentThoughtChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new(thinking.thinking.clone())),
                            )),
                        ))?;
                    }
                    _ => {}
                }
            }
        }

        Ok(replay_tool_calls)
    }
}
