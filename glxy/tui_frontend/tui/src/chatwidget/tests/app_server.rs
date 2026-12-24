use super::*;
use agent_client_protocol::v1::schema::ContentBlock;
use agent_client_protocol::v1::schema::ContentChunk;
use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::v1::schema::SessionNotification;
use agent_client_protocol::v1::schema::SessionUpdate;
use agent_client_protocol::v1::schema::TextContent;
use galaxy_code_acp_client::TurnLifecycleEvent;
use galaxy_code_protocol::protocol::CollabAgentRef;
use galaxy_code_protocol::protocol::CollabAgentStatusEntry;
use galaxy_code_protocol::protocol::CollabWaitingBeginEvent;
use galaxy_code_protocol::protocol::CollabWaitingEndEvent;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn collab_spawn_end_shows_requested_model_and_effort() {
    let (mut chat, mut rx, _ops) = make_chatwidget_manual(/*model_override*/ None).await;
    let sender_thread_id = ThreadId::new();
    let spawned_thread_id = ThreadId::new();

    chat.handle_galaxy_code_event(Event {
        id: "spawn-begin".into(),
        msg: EventMsg::CollabAgentSpawnBegin(CollabAgentSpawnBeginEvent {
            call_id: "call-spawn".to_string(),
            sender_thread_id,
            prompt: "Explore the repo".to_string(),
            model: "gpt-5".to_string(),
            reasoning_effort: ReasoningEffortConfig::High,
        }),
    });
    chat.handle_galaxy_code_event(Event {
        id: "spawn-end".into(),
        msg: EventMsg::CollabAgentSpawnEnd(CollabAgentSpawnEndEvent {
            call_id: "call-spawn".to_string(),
            sender_thread_id,
            new_thread_id: Some(spawned_thread_id),
            new_agent_nickname: Some("Robie".to_string()),
            new_agent_role: Some("explorer".to_string()),
            prompt: "Explore the repo".to_string(),
            model: "gpt-5".to_string(),
            reasoning_effort: ReasoningEffortConfig::High,
            status: AgentStatus::PendingInit,
        }),
    });

    let cells = drain_insert_history(&mut rx);
    let rendered = cells
        .iter()
        .map(|lines| lines_to_single_string(lines))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        rendered.contains("Spawned Robie [explorer] (gpt-5 high)"),
        "expected spawn line to include agent metadata and requested model, got {rendered:?}"
    );
}

#[tokio::test]
async fn user_message_chunk_does_not_duplicate_rendered_prompt() {
    let (mut chat, mut rx, mut op_rx) = make_chatwidget_manual(/*model_override*/ None).await;
    let thread_id = ThreadId::new();
    chat.thread_id = Some(thread_id);

    chat.bottom_pane
        .set_composer_text("Hi, are you there?".to_string(), Vec::new(), Vec::new());
    chat.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    match next_submit_op(&mut op_rx) {
        Op::UserTurn { .. } => {}
        other => panic!("expected Op::UserTurn, got {other:?}"),
    }

    let inserted = drain_insert_history(&mut rx);
    assert_eq!(inserted.len(), 1);
    assert!(lines_to_single_string(&inserted[0]).contains("Hi, are you there?"));

    chat.handle_session_notification(
        SessionNotification::new(
            SessionId::new(thread_id.to_string()),
            SessionUpdate::UserMessageChunk(ContentChunk::new(ContentBlock::Text(
                TextContent::new("Hi, are you there?"),
            ))),
        ),
        /*replay_kind*/ None,
    );

    assert!(drain_insert_history(&mut rx).is_empty());
}

#[tokio::test]
async fn turn_completed_clears_working_status_after_answer_item() {
    let (mut chat, mut rx, _op_rx) = make_chatwidget_manual(/*model_override*/ None).await;

    chat.handle_turn_lifecycle(
        TurnLifecycleEvent::Started(AppServerTurn {
            id: "turn-1".to_string(),
            items: Vec::new(),
            status: AppServerTurnStatus::InProgress,
            error: None,
        }),
        /*replay_kind*/ None,
    );

    assert!(chat.bottom_pane.is_task_running());
    let status = chat
        .bottom_pane
        .status_widget()
        .expect("status indicator should be visible");
    assert_eq!(status.header(), "Working");

    chat.on_agent_message_item_completed(AgentMessageItem {
        id: "msg-1".to_string(),
        content: vec![AgentMessageContent::Text {
            text: "Yes. What do you need?".to_string(),
        }],
        phase: Some(MessagePhase::FinalAnswer),
        memory_citation: None,
    });

    let cells = drain_insert_history(&mut rx);
    assert_eq!(cells.len(), 1);
    assert!(lines_to_single_string(&cells[0]).contains("Yes. What do you need?"));
    assert!(chat.bottom_pane.is_task_running());

    chat.handle_turn_lifecycle(
        TurnLifecycleEvent::Completed(AppServerTurn {
            id: "turn-1".to_string(),
            items: Vec::new(),
            status: AppServerTurnStatus::Completed,
            error: None,
        }),
        /*replay_kind*/ None,
    );

    assert!(!chat.bottom_pane.is_task_running());
    assert!(chat.bottom_pane.status_widget().is_none());
}

#[tokio::test]
async fn failed_turn_lifecycle_renders_error() {
    let (mut chat, mut rx, _op_rx) = make_chatwidget_manual(/*model_override*/ None).await;

    chat.handle_turn_lifecycle(
        TurnLifecycleEvent::Started(AppServerTurn {
            id: "turn-1".to_string(),
            items: Vec::new(),
            status: AppServerTurnStatus::InProgress,
            error: None,
        }),
        /*replay_kind*/ None,
    );
    drain_insert_history(&mut rx);

    chat.handle_turn_lifecycle(
        TurnLifecycleEvent::Completed(AppServerTurn {
            id: "turn-1".to_string(),
            items: Vec::new(),
            status: AppServerTurnStatus::Failed,
            error: Some(galaxy_code_acp_protocol::TurnError {
                message: "permission denied".to_string(),
                galaxy_code_error_info: None,
                additional_details: None,
            }),
        }),
        /*replay_kind*/ None,
    );

    let cells = drain_insert_history(&mut rx);
    assert_eq!(cells.len(), 1);
    assert!(lines_to_single_string(&cells[0]).contains("permission denied"));
    assert!(!chat.bottom_pane.is_task_running());
}

#[tokio::test]
async fn collab_wait_events_render_history() {
    let (mut chat, mut rx, _op_rx) = make_chatwidget_manual(/*model_override*/ None).await;
    let sender_thread_id =
        ThreadId::from_string("019cff70-2599-75e2-af72-b90000000001").expect("valid thread id");
    let receiver_thread_id =
        ThreadId::from_string("019cff70-2599-75e2-af72-b958ce5dc1cc").expect("valid thread id");
    let other_receiver_thread_id =
        ThreadId::from_string("019cff70-2599-75e2-af72-b96db334332d").expect("valid thread id");
    chat.on_collab_event(multi_agents::waiting_begin(CollabWaitingBeginEvent {
        sender_thread_id,
        receiver_thread_ids: vec![receiver_thread_id, other_receiver_thread_id],
        receiver_agents: vec![
            CollabAgentRef {
                thread_id: receiver_thread_id,
                agent_nickname: Some("Robie".to_string()),
                agent_role: Some("explorer".to_string()),
            },
            CollabAgentRef {
                thread_id: other_receiver_thread_id,
                agent_nickname: Some("Ada".to_string()),
                agent_role: Some("reviewer".to_string()),
            },
        ],
        call_id: "wait-1".to_string(),
    }));

    let robie_status = AgentStatus::Completed(Some("Done".to_string()));
    let ada_status = AgentStatus::Running;
    chat.on_collab_event(multi_agents::waiting_end(CollabWaitingEndEvent {
        sender_thread_id,
        call_id: "wait-1".to_string(),
        agent_statuses: vec![
            CollabAgentStatusEntry {
                thread_id: receiver_thread_id,
                agent_nickname: Some("Robie".to_string()),
                agent_role: Some("explorer".to_string()),
                status: robie_status.clone(),
            },
            CollabAgentStatusEntry {
                thread_id: other_receiver_thread_id,
                agent_nickname: Some("Ada".to_string()),
                agent_role: Some("reviewer".to_string()),
                status: ada_status.clone(),
            },
        ],
        statuses: HashMap::from([
            (receiver_thread_id, robie_status),
            (other_receiver_thread_id, ada_status),
        ]),
    }));

    let combined = drain_insert_history(&mut rx)
        .into_iter()
        .map(|lines| lines_to_single_string(&lines))
        .collect::<Vec<_>>()
        .join("\n");
    assert_chatwidget_snapshot!("app_server_collab_wait_items_render_history", combined);
}

#[tokio::test]
async fn server_overloaded_error_renders_warning() {
    let (mut chat, mut rx, _op_rx) = make_chatwidget_manual(/*model_override*/ None).await;

    chat.on_task_started();
    drain_insert_history(&mut rx);

    chat.on_server_overloaded_error("server overloaded".to_string());

    let cells = drain_insert_history(&mut rx);
    assert_eq!(cells.len(), 1);
    assert_eq!(lines_to_single_string(&cells[0]), "⚠ server overloaded\n");
    assert!(!chat.bottom_pane.is_task_running());
}
