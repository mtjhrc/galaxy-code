use crate::status::StatusAccountDisplay;
use crate::status::plan_type_display_name;
use color_eyre::eyre::ContextCompat;
use color_eyre::eyre::Result;
use color_eyre::eyre::WrapErr;
use galaxy_code_acp_client::AcpClient;
use galaxy_code_acp_client::AcpEvent;
use galaxy_code_acp_client::AcpRequestHandle;
use galaxy_code_acp_client::GooseAcpPermissionDecision;
use galaxy_code_acp_client::SacpRequestError;
use galaxy_code_acp_protocol::AuthMode;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_acp_protocol::RequestId;
use galaxy_code_acp_protocol::ServerNotification;
use galaxy_code_acp_protocol::Turn;
use galaxy_code_acp_protocol::TurnCompletedNotification;
use galaxy_code_acp_protocol::TurnStartedNotification;
use galaxy_code_acp_protocol::UserInput as AppServerUserInput;
use galaxy_code_core::config::Config;
use galaxy_code_otel::TelemetryAuthMode;
use galaxy_code_protocol::ThreadId;
use galaxy_code_protocol::openai_models::ModelPreset;
use galaxy_code_protocol::openai_models::ReasoningEffortPreset;
use galaxy_code_protocol::protocol::AskForApproval;
use galaxy_code_protocol::protocol::SandboxPolicy;
use sacp::schema::ContentBlock;
use sacp::schema::ListSessionsRequest;
use sacp::schema::ListSessionsResponse;
use sacp::schema::LoadSessionRequest;
use sacp::schema::LoadSessionResponse;
use sacp::schema::NewSessionRequest;
use sacp::schema::NewSessionResponse;
use sacp::schema::PromptRequest;
use sacp::schema::PromptResponse;
use sacp::schema::SessionConfigKind;
use sacp::schema::SessionConfigOption;
use sacp::schema::SessionConfigSelectOption;
use sacp::schema::SessionConfigSelectOptions;
use sacp::schema::SessionConfigValueId;
use sacp::schema::SetSessionConfigOptionRequest;
use sacp::schema::SetSessionModeRequest;
use sacp::schema::StopReason;
use sacp::schema::TextContent;
use std::path::Path;
use std::path::PathBuf;
use tracing::warn;
use uuid::Uuid;

pub(crate) struct AcpBootstrap {
    pub(crate) account_auth_mode: Option<AuthMode>,
    pub(crate) account_email: Option<String>,
    pub(crate) auth_mode: Option<TelemetryAuthMode>,
    pub(crate) status_account_display: Option<StatusAccountDisplay>,
    pub(crate) plan_type: Option<galaxy_code_protocol::account::PlanType>,
    pub(crate) default_model: String,
    pub(crate) has_chatgpt_account: bool,
    pub(crate) available_models: Vec<ModelPreset>,
    pub(crate) rate_limit_snapshots: Vec<galaxy_code_protocol::protocol::RateLimitSnapshot>,
}

pub(crate) struct AcpSession {
    client: AcpClient,
    remote_cwd_override: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThreadSessionState {
    pub(crate) thread_id: ThreadId,
    pub(crate) forked_from_id: Option<ThreadId>,
    pub(crate) thread_name: Option<String>,
    pub(crate) model: String,
    pub(crate) model_provider_id: String,
    pub(crate) service_tier: Option<galaxy_code_protocol::config_types::ServiceTier>,
    pub(crate) approval_policy: AskForApproval,
    pub(crate) approvals_reviewer: galaxy_code_protocol::config_types::ApprovalsReviewer,
    pub(crate) sandbox_policy: SandboxPolicy,
    pub(crate) cwd: PathBuf,
    pub(crate) reasoning_effort: Option<galaxy_code_protocol::openai_models::ReasoningEffort>,
    pub(crate) history_log_id: u64,
    pub(crate) history_entry_count: u64,
    pub(crate) network_proxy: Option<galaxy_code_protocol::protocol::SessionNetworkProxyRuntime>,
    pub(crate) rollout_path: Option<PathBuf>,
}

pub(crate) struct AcpStartedThread {
    pub(crate) session: ThreadSessionState,
    pub(crate) turns: Vec<Turn>,
}

impl AcpSession {
    pub(crate) fn new(client: AcpClient) -> Self {
        Self {
            client,
            remote_cwd_override: None,
        }
    }

    pub(crate) fn with_remote_cwd_override(mut self, remote_cwd_override: Option<PathBuf>) -> Self {
        self.remote_cwd_override = remote_cwd_override;
        self
    }

    pub(crate) fn remote_cwd_override(&self) -> Option<&Path> {
        self.remote_cwd_override.as_deref()
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self.client, AcpClient::Goose(_))
    }

    pub(crate) async fn bootstrap(&mut self, config: &Config) -> Result<AcpBootstrap> {
        // Bootstrap by creating a throwaway session to read available models.
        // TODO: The backend should expose a standalone model-list endpoint so
        //       we don't have to create (and leak) a session for this.
        let handle = self.client.request_handle();
        let cwd = self
            .remote_cwd_override
            .clone()
            .unwrap_or_else(|| config.cwd.clone());
        let session = create_sacp_session(&handle, &cwd, None)
            .await
            .wrap_err("failed to create session for model list during bootstrap")?;
        let config_options = session.config_options.as_deref().unwrap_or(&[]);
        let provider = normalized_provider_id(
            session_config_select_value(config_options, "provider").unwrap_or_default(),
        );
        let available_models = models_from_config_options(&provider, config_options);
        let default_model = config
            .model
            .clone()
            .or_else(|| {
                available_models
                    .iter()
                    .find(|m| m.is_default)
                    .map(|m| m.model.clone())
            })
            .or_else(|| available_models.first().map(|m| m.model.clone()))
            .wrap_err("bootstrap returned no models")?;

        Ok(AcpBootstrap {
            account_auth_mode: None,
            account_email: None,
            auth_mode: None,
            status_account_display: None,
            plan_type: None,
            default_model,
            has_chatgpt_account: false,
            available_models,
            rate_limit_snapshots: Vec::new(),
        })
    }

    pub(crate) async fn next_event(&mut self) -> Option<AcpEvent> {
        self.client.next_event().await
    }

    /// Create a new SACP session (equivalent to the old `thread/start`).
    pub(crate) async fn start_session(&mut self, config: &Config) -> Result<AcpStartedThread> {
        let handle = self.client.request_handle();
        let cwd = self
            .remote_cwd_override
            .clone()
            .unwrap_or_else(|| config.cwd.clone());

        let approval_policy = Some(config.permissions.approval_policy.value().into());
        let session = create_sacp_session(&handle, &cwd, approval_policy)
            .await
            .wrap_err("session/new failed during TUI bootstrap")?;
        let session_id = session.session_id.to_string();
        let mut config_options = session.config_options.clone().unwrap_or_default();

        // Apply provider/model config if available.
        if !config.model_provider_id.is_empty() {
            config_options =
                set_config_option(&handle, &session_id, "provider", &config.model_provider_id)
                    .await?;
        }
        if let Some(model) = config.model.as_deref() {
            config_options = set_config_option(&handle, &session_id, "model", model).await?;
        }

        let provider = normalized_provider_id(
            session_config_select_value(&config_options, "provider").unwrap_or_default(),
        );
        let model = session_config_select_value(&config_options, "model").unwrap_or_default();

        let thread_id = ThreadId::from_string(&session_id)
            .map_err(|e| color_eyre::eyre::eyre!("invalid session id: {e}"))?;

        Ok(AcpStartedThread {
            session: ThreadSessionState {
                thread_id,
                forked_from_id: None,
                thread_name: None,
                model,
                model_provider_id: provider,
                service_tier: None,
                approval_policy: config.permissions.approval_policy.value(),
                approvals_reviewer: config.approvals_reviewer,
                sandbox_policy: config.permissions.sandbox_policy.get().clone(),
                cwd,
                reasoning_effort: None,
                history_log_id: 0,
                history_entry_count: 0,
                network_proxy: None,
                rollout_path: None,
            },
            turns: Vec::new(),
        })
    }

    /// Load an existing session by ID (session restore via SACP `session/load`).
    ///
    /// This replaces the old broken `thread/resume` that was creating a new
    /// session instead of restoring. The backend's `on_load_session` replays
    /// the full message history via `SessionNotification` events before
    /// returning the response.
    pub(crate) async fn load_session(
        &mut self,
        session_id: String,
        config: &Config,
    ) -> Result<AcpStartedThread> {
        let handle = self.client.request_handle();
        let cwd = self
            .remote_cwd_override
            .clone()
            .unwrap_or_else(|| config.cwd.clone());

        let response: LoadSessionResponse = handle
            .send_sacp_request(LoadSessionRequest::new(session_id.clone(), &cwd))
            .await
            .map_err(|e| color_eyre::eyre::eyre!("session/load failed: {e}"))?;

        let config_options = response.config_options.as_deref().unwrap_or(&[]);
        let provider = normalized_provider_id(
            session_config_select_value(config_options, "provider").unwrap_or_default(),
        );
        let model = session_config_select_value(config_options, "model").unwrap_or_default();

        let thread_id = ThreadId::from_string(&session_id)
            .map_err(|e| color_eyre::eyre::eyre!("invalid session id: {e}"))?;

        // Determine approval policy from response modes, falling back to config.
        let approval_policy = config.permissions.approval_policy.value();

        Ok(AcpStartedThread {
            session: ThreadSessionState {
                thread_id,
                forked_from_id: None,
                thread_name: None,
                model,
                model_provider_id: provider,
                service_tier: None,
                approval_policy,
                approvals_reviewer: config.approvals_reviewer,
                sandbox_policy: config.permissions.sandbox_policy.get().clone(),
                cwd,
                reasoning_effort: None,
                history_log_id: 0,
                history_entry_count: 0,
                network_proxy: None,
                rollout_path: None,
            },
            // Turns are replayed via SessionNotification events from the
            // backend, not in the LoadSessionResponse itself. The TUI will
            // receive them through the normal notification channel.
            turns: Vec::new(),
        })
    }

    /// Fork: currently creates a new session (same as start).
    ///
    /// Real fork semantics (SACP `session/fork`) are unstable and not yet
    /// wired up. For now, fork is equivalent to starting a fresh session.
    pub(crate) async fn fork_session(
        &mut self,
        _thread_id: ThreadId,
        config: &Config,
    ) -> Result<AcpStartedThread> {
        // TODO: Use SACP `session/fork` once the feature is stable.
        self.start_session(config).await
    }

    /// List sessions via SACP `session/list`.
    pub(crate) async fn session_list(
        &self,
        cwd: Option<&Path>,
        cursor: Option<String>,
    ) -> Result<ListSessionsResponse> {
        let handle = self.client.request_handle();
        let mut request = ListSessionsRequest::new();
        if let Some(cwd) = cwd {
            request = request.cwd(cwd.to_path_buf());
        }
        if let Some(cursor) = cursor {
            request = request.cursor(cursor);
        }
        handle
            .send_sacp_request(request)
            .await
            .map_err(|e| color_eyre::eyre::eyre!("session/list failed: {e}"))
    }

    /// Send a prompt to the current session (equivalent to old `turn/start`).
    ///
    /// This spawns the prompt as an async task so the TUI can continue
    /// rendering. `TurnStarted` / `TurnCompleted` notifications are
    /// synthesized and injected into the event channel.
    pub(crate) async fn send_prompt(
        &mut self,
        session_id: String,
        items: Vec<galaxy_code_protocol::user_input::UserInput>,
        model: Option<&str>,
    ) -> Result<Turn> {
        let handle = self.client.request_handle();

        // Optionally set the model config option before prompting.
        if let Some(model) = model {
            set_config_option(&handle, &session_id, "model", model).await?;
        }

        // Build the turn object for notifications.
        let turn = turn_from_inputs(&items);

        // Send TurnStarted notification.
        let _ = handle
            .event_tx()
            .send(AcpEvent::ServerNotification(
                ServerNotification::TurnStarted(TurnStartedNotification {
                    thread_id: session_id.clone(),
                    turn: turn.clone(),
                }),
            ))
            .await;

        // Build the SACP prompt request.
        let content_blocks: Vec<ContentBlock> = items
            .iter()
            .map(|input| {
                let text = match input {
                    galaxy_code_protocol::user_input::UserInput::Text { text, .. } => text.clone(),
                    &_ => String::new(),
                };
                ContentBlock::Text(TextContent::new(text))
            })
            .collect();
        let prompt_request = PromptRequest::new(session_id.clone(), content_blocks);

        // Spawn the prompt as an async task — it may take minutes.
        let turn_for_task = turn.clone();
        let event_tx = handle.event_tx().clone();
        let session_id_for_task = session_id;
        tokio::spawn(async move {
            let completion_result: std::result::Result<Turn, SacpRequestError> = async {
                let prompt_response: PromptResponse =
                    handle.send_sacp_request(prompt_request).await?;
                let status = match prompt_response.stop_reason {
                    StopReason::Cancelled => galaxy_code_acp_protocol::TurnStatus::Interrupted,
                    StopReason::EndTurn => galaxy_code_acp_protocol::TurnStatus::Completed,
                    _ => galaxy_code_acp_protocol::TurnStatus::Completed,
                };
                Ok(Turn {
                    status,
                    ..turn_for_task.clone()
                })
            }
            .await;

            match completion_result {
                Ok(completed_turn) => {
                    if let Err(err) = event_tx
                        .send(AcpEvent::ServerNotification(
                            ServerNotification::TurnCompleted(TurnCompletedNotification {
                                thread_id: session_id_for_task.clone(),
                                turn: completed_turn,
                            }),
                        ))
                        .await
                    {
                        warn!("failed to forward turn completion notification: {err}");
                    }
                }
                Err(err) => {
                    let failed_turn = Turn {
                        status: galaxy_code_acp_protocol::TurnStatus::Failed,
                        error: Some(galaxy_code_acp_protocol::TurnError {
                            message: err.to_string(),
                            galaxy_code_error_info: None,
                            additional_details: None,
                        }),
                        ..turn_for_task.clone()
                    };
                    if let Err(send_err) = event_tx
                        .send(AcpEvent::ServerNotification(
                            ServerNotification::TurnCompleted(TurnCompletedNotification {
                                thread_id: session_id_for_task,
                                turn: failed_turn,
                            }),
                        ))
                        .await
                    {
                        warn!("failed to forward turn failure notification: {send_err}");
                    }
                }
            }
        });

        Ok(turn)
    }

    // --- Stubs: these methods were already non-functional in the old code ---
    // They are kept as stubs so the UI remains wired up.
    // TODO: Implement these via proper SACP calls as the backend adds support.

    /// Cancel an in-flight prompt turn via SACP `session/cancel`.
    ///
    /// This sends a fire-and-forget notification to the backend, which will
    /// cancel the ongoing agent turn and respond with `StopReason::Cancelled`
    /// on the `PromptResponse`.
    pub(crate) async fn turn_interrupt(
        &mut self,
        thread_id: ThreadId,
        _turn_id: String,
    ) -> Result<()> {
        let handle = self.client.request_handle();
        handle
            .send_sacp_notification(sacp::schema::CancelNotification::new(thread_id.to_string()))
            .await
            .map_err(|e| color_eyre::eyre::eyre!("session/cancel failed: {e}"))
    }

    pub(crate) async fn turn_steer(
        &mut self,
        _thread_id: ThreadId,
        _turn_id: String,
        _items: Vec<galaxy_code_protocol::user_input::UserInput>,
    ) -> Result<()> {
        // TODO: not yet implemented in SACP
        Ok(())
    }

    pub(crate) async fn thread_set_name(
        &mut self,
        _thread_id: ThreadId,
        _name: String,
    ) -> Result<()> {
        // TODO: not yet implemented in SACP
        Ok(())
    }

    pub(crate) async fn thread_unsubscribe(&mut self, _thread_id: ThreadId) -> Result<()> {
        // TODO: not yet implemented in SACP
        Ok(())
    }

    pub(crate) async fn thread_compact_start(&mut self, _thread_id: ThreadId) -> Result<()> {
        // TODO: not yet implemented in SACP
        Ok(())
    }

    pub(crate) async fn thread_shell_command(
        &mut self,
        _thread_id: ThreadId,
        _command: String,
    ) -> Result<()> {
        // TODO: not yet implemented in SACP
        Ok(())
    }

    pub(crate) async fn thread_background_terminals_clean(
        &mut self,
        _thread_id: ThreadId,
    ) -> Result<()> {
        // TODO: not yet implemented in SACP
        Ok(())
    }

    pub(crate) async fn thread_rollback(
        &mut self,
        _thread_id: ThreadId,
        _num_turns: u32,
    ) -> Result<()> {
        // TODO: not yet implemented in SACP
        Err(color_eyre::eyre::eyre!(
            "thread/rollback is not yet supported"
        ))
    }

    pub(crate) async fn review_start(
        &mut self,
        _thread_id: ThreadId,
        _review_request: galaxy_code_protocol::protocol::ReviewRequest,
    ) -> Result<()> {
        // TODO: not yet implemented in SACP
        Err(color_eyre::eyre::eyre!("review/start is not yet supported"))
    }

    pub(crate) async fn reload_user_config(&mut self) -> Result<()> {
        // TODO: not yet implemented in SACP
        Ok(())
    }

    pub(crate) async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> std::io::Result<()> {
        self.client.reject_server_request(request_id, error).await
    }

    pub(crate) async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: serde_json::Value,
    ) -> std::io::Result<()> {
        self.client.resolve_server_request(request_id, result).await
    }

    pub(crate) async fn resolve_permission_request(
        &self,
        request_id: RequestId,
        decision: GooseAcpPermissionDecision,
    ) -> std::io::Result<()> {
        self.client
            .resolve_permission_request(request_id, decision)
            .await
    }

    pub(crate) async fn shutdown(self) -> std::io::Result<()> {
        self.client.shutdown().await
    }

    pub(crate) fn request_handle(&self) -> AcpRequestHandle {
        self.client.request_handle()
    }
}

// ---------------------------------------------------------------------------
// SACP helpers
// ---------------------------------------------------------------------------

async fn create_sacp_session(
    handle: &AcpRequestHandle,
    cwd: &Path,
    approval_policy: Option<galaxy_code_acp_protocol::AskForApproval>,
) -> Result<NewSessionResponse> {
    let session: NewSessionResponse = handle
        .send_sacp_request(NewSessionRequest::new(cwd.to_path_buf()).mcp_servers(Vec::new()))
        .await
        .map_err(|e| color_eyre::eyre::eyre!("session/new failed: {e}"))?;
    let mode = goose_mode_id_for_policy(approval_policy);
    let _: sacp::schema::SetSessionModeResponse = handle
        .send_sacp_request(SetSessionModeRequest::new(
            session.session_id.clone(),
            mode.to_string(),
        ))
        .await
        .map_err(|e| color_eyre::eyre::eyre!("session/set_mode failed: {e}"))?;
    Ok(session)
}

async fn set_config_option(
    handle: &AcpRequestHandle,
    session_id: &str,
    config_id: &str,
    value: &str,
) -> Result<Vec<SessionConfigOption>> {
    let config_id_owned = config_id.to_string();
    let response: sacp::schema::SetSessionConfigOptionResponse = handle
        .send_sacp_request(SetSessionConfigOptionRequest::new(
            session_id.to_string(),
            config_id.to_string(),
            SessionConfigValueId::new(value.to_string()),
        ))
        .await
        .map_err(|e| {
            color_eyre::eyre::eyre!("set config option `{config_id_owned}` failed: {e}")
        })?;
    Ok(response.config_options)
}

fn goose_mode_id_for_policy(
    policy: Option<galaxy_code_acp_protocol::AskForApproval>,
) -> &'static str {
    match policy {
        Some(galaxy_code_acp_protocol::AskForApproval::Never) => "auto",
        _ => "approve",
    }
}

fn normalized_provider_id(provider_id: String) -> String {
    if provider_id == "goose" {
        String::new()
    } else {
        provider_id
    }
}

fn session_config_select_value(config_options: &[SessionConfigOption], id: &str) -> Option<String> {
    config_options.iter().find_map(|option| {
        if option.id.to_string() != id {
            return None;
        }
        let SessionConfigKind::Select(select) = &option.kind else {
            return None;
        };
        Some(select.current_value.to_string())
    })
}

fn session_config_select_options(
    config_options: &[SessionConfigOption],
    id: &str,
) -> Vec<SessionConfigSelectOption> {
    config_options
        .iter()
        .find_map(|option| {
            if option.id.to_string() != id {
                return None;
            }
            let SessionConfigKind::Select(select) = &option.kind else {
                return None;
            };
            Some(match &select.options {
                SessionConfigSelectOptions::Ungrouped(options) => options.clone(),
                SessionConfigSelectOptions::Grouped(groups) => groups
                    .iter()
                    .flat_map(|group| group.options.iter())
                    .cloned()
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
        })
        .unwrap_or_default()
}

fn models_from_config_options(
    provider_id: &str,
    config_options: &[SessionConfigOption],
) -> Vec<ModelPreset> {
    let current_model_id = session_config_select_value(config_options, "model").unwrap_or_default();
    let model_options = session_config_select_options(config_options, "model");
    model_options
        .into_iter()
        .map(|model| {
            let model_id = model.value.to_string();
            let display_name = if provider_id.is_empty() {
                model_id.clone()
            } else {
                format!("{provider_id}/{model_id}")
            };
            ModelPreset {
                id: display_name.clone(),
                model: model_id.clone(),
                display_name,
                description: model.description.unwrap_or_default(),
                default_reasoning_effort:
                    galaxy_code_protocol::openai_models::ReasoningEffort::Medium,
                supported_reasoning_efforts: vec![ReasoningEffortPreset {
                    effort: galaxy_code_protocol::openai_models::ReasoningEffort::Medium,
                    description: "Default".to_string(),
                }],
                supports_personality: false,
                is_default: model_id == current_model_id,
                upgrade: None,
                show_in_picker: true,
                availability_nux: None,
                supported_in_api: true,
                input_modalities: galaxy_code_protocol::openai_models::default_input_modalities(),
            }
        })
        .collect()
}

fn turn_from_inputs(items: &[galaxy_code_protocol::user_input::UserInput]) -> Turn {
    let content: Vec<AppServerUserInput> = items
        .iter()
        .map(|input| match input {
            galaxy_code_protocol::user_input::UserInput::Text { text, .. } => {
                AppServerUserInput::Text {
                    text: text.clone(),
                    text_elements: Vec::new(),
                }
            }
            &_ => AppServerUserInput::Text {
                text: String::new(),
                text_elements: Vec::new(),
            },
        })
        .collect();
    Turn {
        id: Uuid::new_v4().to_string(),
        items: if content.is_empty() {
            Vec::new()
        } else {
            vec![galaxy_code_acp_protocol::ThreadItem::UserMessage {
                id: Uuid::new_v4().to_string(),
                content,
            }]
        },
        status: galaxy_code_acp_protocol::TurnStatus::InProgress,
        error: None,
    }
}

pub(crate) fn status_account_display_from_auth_mode(
    auth_mode: Option<AuthMode>,
    plan_type: Option<galaxy_code_protocol::account::PlanType>,
) -> Option<StatusAccountDisplay> {
    match auth_mode {
        Some(AuthMode::ApiKey) => Some(StatusAccountDisplay::ApiKey),
        Some(AuthMode::Chatgpt) | Some(AuthMode::ChatgptAuthTokens) => {
            Some(StatusAccountDisplay::ChatGpt {
                email: None,
                plan: plan_type.map(plan_type_display_name),
            })
        }
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn status_account_display_from_auth_mode_uses_remapped_plan_labels() {
        let business = status_account_display_from_auth_mode(
            Some(AuthMode::Chatgpt),
            Some(galaxy_code_protocol::account::PlanType::EnterpriseCbpUsageBased),
        );
        assert!(matches!(
            business,
            Some(StatusAccountDisplay::ChatGpt {
                email: None,
                plan: Some(ref plan),
            }) if plan == "Enterprise"
        ));

        let team = status_account_display_from_auth_mode(
            Some(AuthMode::Chatgpt),
            Some(galaxy_code_protocol::account::PlanType::SelfServeBusinessUsageBased),
        );
        assert!(matches!(
            team,
            Some(StatusAccountDisplay::ChatGpt {
                email: None,
                plan: Some(ref plan),
            }) if plan == "Business"
        ));
    }

    #[test]
    fn turn_from_inputs_creates_valid_turn() {
        let items = vec![galaxy_code_protocol::user_input::UserInput::Text {
            text: "hello".to_string(),
            text_elements: Vec::new(),
        }];
        let turn = turn_from_inputs(&items);
        assert_eq!(
            turn.status,
            galaxy_code_acp_protocol::TurnStatus::InProgress
        );
        assert_eq!(turn.items.len(), 1);
    }
}
