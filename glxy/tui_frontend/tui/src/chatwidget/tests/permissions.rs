use super::*;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn both_permission_commands_request_the_current_executors() {
    let (mut chat, mut rx, mut op_rx) = make_chatwidget_manual(None).await;
    let active = ThreadId::new();
    chat.thread_id = Some(active);
    for command in [SlashCommand::Permissions, SlashCommand::Approvals] {
        chat.dispatch_command(command);
        let AppEvent::ExecutorPermissions {
            thread_id,
            change: None,
        } = rx.try_recv().unwrap()
        else {
            panic!("expected an executor permission inventory request");
        };
        assert_eq!(thread_id, active);
        assert_matches!(rx.try_recv(), Err(TryRecvError::Empty));
        assert_matches!(op_rx.try_recv(), Err(TryRecvError::Empty));
    }
}

#[tokio::test]
async fn permissions_without_session_or_executors() {
    let (mut chat, mut rx, _) = make_chatwidget_manual(None).await;
    chat.dispatch_command(SlashCommand::Permissions);
    let id = ThreadId::new();
    chat.thread_id = Some(id);
    chat.show_executor_permissions(id, Vec::new());
    let rendered = lines_to_single_string(&drain_insert_history(&mut rx).concat());
    insta::assert_snapshot!(rendered.trim_end(), @r"
    ■ Start a session to manage executor permissions.

    • No executors attached to this session.
    ");
}

#[tokio::test]
async fn executor_permission_picker_is_bound_to_session_and_target() {
    use glxy_sdk::custom_requests::ExecutorPermission;
    use glxy_sdk::custom_requests::ExecutorPermissionInfo;
    let (mut chat, mut rx, _) = make_chatwidget_manual(None).await;
    let thread_id = ThreadId::new();
    chat.thread_id = Some(thread_id);
    let target = ExecutorPermissionInfo {
        executor: "e1".into(),
        name: "workstation".into(),
        root: "/work".into(),
        via: "server".into(),
        permission: ExecutorPermission::Ask,
    };
    let mut guest = target.clone();
    guest.executor = "e2".into();
    guest.name = "sandbox".into();
    guest.via = "e1".into();
    guest.permission = ExecutorPermission::Allow;
    chat.show_executor_permissions(thread_id, vec![target, guest]);
    assert_chatwidget_snapshot!("executor_permissions", render_bottom_popup(&chat, 90));
    chat.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let AppEvent::ChooseExecutorPermission {
        thread_id: session,
        target,
    } = rx.try_recv().unwrap()
    else {
        panic!("expected executor selection")
    };
    assert_eq!(thread_id, session);
    chat.choose_executor_permission(thread_id, target);
    assert_chatwidget_snapshot!("executor_permission_modes", render_bottom_popup(&chat, 90));
    chat.handle_key_event(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    chat.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let AppEvent::ExecutorPermissions {
        thread_id: session,
        change: Some(change),
    } = rx.try_recv().unwrap()
    else {
        panic!("expected permission change")
    };
    assert_eq!(
        (session, change.executor.as_str(), change.permission),
        (thread_id, "e1", ExecutorPermission::Allow)
    );
}
