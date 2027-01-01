//! A delegate owns its history entry for the lifetime of the task, independent
//! of the temporary result cache consumed by load.
use super::*;

impl SummonClient {
    async fn track_delegate(
        &self,
        parent: &crate::session::Session,
        id: &str,
        title: &str,
    ) -> Result<Option<tokio_util::sync::DropGuard>, String> {
        let Some(thread) = parent.thread_id.as_deref() else {
            return Ok(None);
        };
        let threads =
            crate::session::ThreadManager::new(self.context.session_manager.storage().clone());
        let title = format!(
            "{id} · {}",
            title.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        let child = threads
            .record_delegate(thread, id, &title)
            .await
            .map_err(|e| e.to_string())?;
        Ok(self
            .context
            .extension_manager
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .and_then(|manager| {
                manager.delegate_observer.get().map(|observe| {
                    let finished = CancellationToken::new();
                    observe(child, id.to_owned(), finished.clone());
                    finished.drop_guard()
                })
            }))
    }

    pub(super) async fn start_delegate(
        &self,
        session: &crate::session::Session,
        params: DelegateParams,
        task_config: TaskConfig,
        cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, String> {
        let max_tasks = max_background_tasks();
        if params.r#async && self.background_tasks.lock().await.len() >= max_tasks {
            return Err(format!("Maximum {max_tasks} background tasks already running. Wait for completion or use sync mode."));
        }

        let description = Self::get_task_description(&params);
        let instructions = params
            .instructions
            .filter(|s| !s.trim().is_empty())
            .ok_or("Must provide non-empty instructions")?;
        let sessions = self.context.session_manager.clone();
        let task_id = sessions
            .create_session(
                session.working_dir.clone(),
                description.clone(),
                SessionType::SubAgent,
            )
            .await
            .map_err(|e| format!("Failed to create subagent session: {e}"))?
            .id;
        let guard = self.track_delegate(session, &task_id, &description).await?;
        let notification_buffer = Arc::new(Mutex::new(Vec::new()));
        let (notif_tx, notif_rx) = mpsc::unbounded_channel();
        Self::spawn_notification_bridge(
            notif_rx,
            self.notification_subscribers.clone(),
            notification_buffer.clone(),
        );
        let mut run = SubagentRunParams {
            config: AgentConfig::new(
                sessions,
                crate::config::permission::PermissionManager::instance(),
                None,
                true,
            ),
            instructions,
            task_config,
            return_last_only: true,
            session_id: task_id.clone(),
            cancellation_token: Some(cancellation_token),
            turns: None,
            on_message: None,
            notification_tx: Some(notif_tx),
        };
        let mut meta = Meta::new();
        meta.0
            .insert("subagent_session_id".into(), task_id.clone().into());
        if !params.r#async {
            let result = match run_subagent_task(run).await {
                Ok(text) => CallToolResult::success(vec![Content::text(text)]),
                Err(e) => {
                    CallToolResult::error(vec![Content::text(format!("Delegation failed: {e}"))])
                }
            };
            return Ok(result.with_meta(Some(meta)));
        }

        let turns = Arc::new(AtomicU32::new(0));
        let last_activity = Arc::new(AtomicU64::new(current_epoch_millis()));
        let activity = last_activity.clone();
        run.turns = Some(turns.clone());
        run.on_message = Some(Arc::new(move |_| {
            activity.store(current_epoch_millis(), Ordering::Relaxed);
        }));
        let task_token = CancellationToken::new();
        run.cancellation_token = Some(task_token.clone());
        let handle = tokio::spawn(async move {
            let _guard = guard;
            run_subagent_task(run).await
        });
        let task = BackgroundTask {
            id: task_id.clone(),
            description,
            started_at: Instant::now(),
            turns,
            last_activity,
            handle,
            cancellation_token: task_token,
            notification_buffer,
        };
        self.background_tasks
            .lock()
            .await
            .insert(task_id.clone(), task);
        Ok(
            CallToolResult::structured(serde_json::json!({"task_id": task_id}))
                .with_meta(Some(meta)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::ExtensionManager;
    use crate::conversation::message::Message;
    use crate::model::ModelConfig;
    use crate::providers::base::MessageStream;
    use crate::providers::base::Provider;
    use crate::providers::base::ProviderUsage;
    use crate::providers::base::Usage;
    use crate::providers::errors::ProviderError;
    use crate::session::ThreadManager;
    use pretty_assertions::assert_eq;

    struct StreamingProvider;

    #[async_trait]
    impl Provider for StreamingProvider {
        fn get_name(&self) -> &str {
            "mock"
        }
        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new("mock").unwrap()
        }
        async fn stream(
            &self,
            _: &ModelConfig,
            _: &str,
            _: &str,
            _: &[Message],
            _: &[Tool],
        ) -> Result<MessageStream, ProviderError> {
            let usage = ProviderUsage::new("mock".into(), Usage::default());
            Ok(Box::pin(futures::stream::iter([
                Ok((
                    Some(Message::assistant().with_id("reply").with_text("first ")),
                    None,
                )),
                Ok((
                    Some(Message::assistant().with_id("reply").with_text("second")),
                    Some(usage),
                )),
            ])))
        }
    }

    #[tokio::test]
    async fn streamed_delegate_returns_a_loadable_id_and_retains_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manager = Arc::new(ExtensionManager::new_without_provider(dir.path().into()));
        let mut context = manager.get_context().clone();
        context.extension_manager = Some(Arc::downgrade(&manager));
        let sessions = &context.session_manager;
        let db = ThreadManager::new(sessions.storage().clone());
        let root = db.create_thread(None, None, None).await?.id;
        let mut parent = sessions
            .create_session(dir.path().into(), "Main".into(), SessionType::Acp)
            .await?;
        parent.thread_id = Some(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        manager.delegate_observer.get_or_init(|| {
            Arc::new(move |child, id, done| {
                tx.send((child, id, done)).unwrap();
            })
        });
        let client = SummonClient::new(context)?;
        let params = DelegateParams {
            instructions: Some("Write a chapter".into()),
            r#async: true,
            ..Default::default()
        };
        let config = TaskConfig::new(Arc::new(StreamingProvider), &parent.id, dir.path(), vec![]);
        let result = client
            .start_delegate(&parent, params, config, CancellationToken::new())
            .await
            .unwrap();
        let (child, id, done) = rx.try_recv()?;
        assert_eq!(
            result.structured_content,
            Some(serde_json::json!({"task_id":id}))
        );
        let loaded = client
            .handle_load(&parent.id, Some(rmcp::object!({"source":id})))
            .await
            .unwrap();
        let text = &loaded.content[0].as_text().unwrap().text;
        assert!(text.contains("second"), "{text}");
        assert!(text.contains("(1 turn)"), "{text}");
        assert!(done.is_cancelled());
        assert_eq!(db.delegates(&root).await?, vec![(child, id)]);
        Ok(())
    }
}
