//! Foreground calls and detached Python tasks share the same inspection,
//! approval, dispatch, and response path.
use super::agent::ToolStreamItem;
use super::code::Programs;
use super::Agent;
use super::AgentEvent;
use crate::conversation::message::Message;
use crate::conversation::message::ToolRequest;
use crate::permission::PermissionCheckResult;
use crate::session::Session;
use anyhow::Result;
use futures::stream;
use futures::stream::BoxStream;
use futures::StreamExt;
use futures::TryStreamExt;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

impl Agent {
    pub(super) fn execute_batch<'a>(
        &'a self,
        session: &'a Session,
        history: &'a [Message],
        remaining_requests: Vec<ToolRequest>,
        responses: &'a mut HashMap<String, Message>,
        programs: &'a mut Programs,
        cancel_token: Option<CancellationToken>,
    ) -> BoxStream<'a, Result<AgentEvent>> {
        Box::pin(async_stream::try_stream! {
            // Run all tool inspectors
            let inspection_results = self.tool_inspection_manager
                .inspect_tools(
                    &session.id,
                    &remaining_requests,
                    history,
                )
                .await?;

            let mut permission_check_result = self.tool_inspection_manager
                .process_inspection_results_with_permission_inspector(
                    &remaining_requests,
                    &inspection_results,
                )
                .unwrap_or_else(|| {
                    let mut result = PermissionCheckResult {
                        approved: vec![],
                        needs_approval: vec![],
                        denied: vec![],
                    };
                    result.needs_approval.extend(remaining_requests.iter().cloned());
                    result
                });

            {
                let mut tool_approval_stream = self.handle_approval_tool_requests(
                    &permission_check_result.needs_approval,
                    &mut permission_check_result.approved,
                    responses,
                    &inspection_results,
                );

                while let Some(msg) = tool_approval_stream.try_next().await? {
                    yield AgentEvent::Message(msg);
                }
            }

            programs.enqueue(&mut permission_check_result.approved);
            let tool_futures = self.handle_approved_and_denied_tools(
                &permission_check_result,
                responses,
                cancel_token.clone(),
                session,
            ).await?;

            let with_id = tool_futures
                .into_iter()
                .map(|(request_id, stream)| {
                    stream.map(move |item| (request_id.clone(), item))
                })
                .collect::<Vec<_>>();

            let mut combined = stream::select_all(with_id);

            loop {
                if cancel_token.as_ref().is_some_and(CancellationToken::is_cancelled) {
                    break;
                }

                for msg in self.drain_elicitation_messages(&session.id).await {
                    yield AgentEvent::Message(msg);
                }

                tokio::select! {
                    biased;

                    tool_item = combined.next() => {
                        match tool_item {
                            Some((request_id, item)) => {
                                match item {
                                    ToolStreamItem::Result(output) => {
                                        if let Some(response) = responses.get_mut(&request_id) {
                                            let metadata = remaining_requests.iter().find(|r| r.id == request_id).and_then(|r| r.metadata.as_ref());
                                            response.add_tool_response_with_metadata(request_id, output, metadata);
                                        }
                                    }
                                    ToolStreamItem::Message(msg) => {
                                        yield AgentEvent::McpNotification((request_id, msg));
                                    }
                                }
                            }
                            None => break,
                        }
                    }

                    _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {
                        // Continue loop to drain elicitation messages
                    }
                }
            }

            // check for remaining elicitation messages after all tools complete
            for msg in self.drain_elicitation_messages(&session.id).await {
                yield AgentEvent::Message(msg);
            }

        })
    }
}
