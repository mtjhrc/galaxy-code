use super::*;

#[tokio::test]
async fn subagent_mail_wakes_root_and_streams_one_reply() {
    let (mut chat, mut rx, _ops) = make_chatwidget_manual(None).await;
    let root = ThreadId::new().to_string();
    let state = |state: &str| {
        acp::SessionUpdate::SessionInfoUpdate(acp::SessionInfoUpdate::new().meta(
            acp::Meta::from_iter([("glxy/mailTurn".into(), serde_json::json!({"state": state}))]),
        ))
    };
    let chunk = |text: &str| {
        acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
            acp::TextContent::new(text.to_owned()),
        )))
    };
    for update in [
        state("running"),
        chunk("Here"),
        chunk("'s"),
        chunk(" the corrected"),
        chunk(" **report**."),
        state("idle"),
    ] {
        chat.handle_session_notification(acp::SessionNotification::new(root.clone(), update), None);
    }
    assert!(!chat.agent_turn_running);
    let lines = drain_insert_history(&mut rx).concat();
    insta::assert_snapshot!(lines_to_single_string(&lines), @"• Here's the corrected report.");
}
