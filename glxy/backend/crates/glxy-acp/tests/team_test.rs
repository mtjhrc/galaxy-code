use crate::common_tests::fixtures::run_test;
use crate::common_tests::fixtures::send_custom;
use crate::common_tests::fixtures::server::AcpServerConnection;
use crate::common_tests::fixtures::Connection;
use crate::common_tests::fixtures::OpenAiFixture;
use crate::common_tests::fixtures::PermissionDecision;
use crate::common_tests::fixtures::Session;
use crate::common_tests::fixtures::TestConnectionConfig;
use agent_client_protocol::v1::schema::SessionUpdate;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::time::Duration;

// Tool title requests race with agent turns. Only turns advertise tools,
// so a title request must not consume the next scripted reply.
const AGENT_TURN: &str = r#""tools":["#;
const REPLY: &str = include_str!("test_data/openai_tool_result.txt");

async fn wait_idle(conn: &AcpServerConnection, id: &str, count: usize) {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let notified = conn.next_update();
            let idle = conn
                .events()
                .iter()
                .filter(|n| {
                    if let SessionUpdate::SubagentUpdate(sub) = &n.update {
                        let v = serde_json::to_value(sub).unwrap();
                        return v["sessionId"] == id && v["state"]["state"] == "idle";
                    }
                    false
                })
                .count();
            if idle >= count {
                return;
            }
            notified.await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing idle for {id}: {:?}", conn.events()));
}

#[test]
fn team_roundtrip() {
    run_test(async {
        let dir = tempfile::tempdir().unwrap();
        let config = || TestConnectionConfig {
            data_root: dir.path().to_owned(),
            subagents: true,
            ..Default::default()
        };
        let spawn = include_str!("test_data/openai_tool_call.txt")
            .replace("mcp-fixture__get_code", "spawn_agent")
            .replace(
                r#""arguments":"{}""#,
                r#""arguments":"{\"title\":\"Scout\",\"instructions\":\"check files\"}""#,
            );
        let fixture = OpenAiFixture::new(
            vec![
                ("start team".into(), spawn.leak()),
                (AGENT_TURN.into(), REPLY),
                (AGENT_TURN.into(), REPLY),
                ("follow up".into(), REPLY),
            ],
            AcpServerConnection::expected_session_id(),
        )
        .await;
        let mut conn = AcpServerConnection::new(config(), fixture).await;
        let mut session = conn.new_session().await.unwrap().session;
        let root = session.session_id().0.to_string();
        session
            .prompt("start team", PermissionDecision::Cancel)
            .await
            .unwrap();
        let id = conn
            .events()
            .iter()
            .find_map(|n| match &n.update {
                SessionUpdate::SubagentUpdate(u) => Some(u.session_id.0.to_string()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no child: {:?}", conn.events()));
        wait_idle(&conn, &id, 2).await;
        let req = json!({"sessionId":root,"recipientSessionId":id,"clientMessageId":"u1","content":[{"type":"text","text":"follow up"}]});
        let send = || send_custom(conn.cx(), "_glxy/agent/message", req.clone());
        let ack = send().await.unwrap();
        assert_eq!(send().await.unwrap(), ack);
        wait_idle(&conn, &id, 3).await;
        assert_eq!(conn.list_sessions().await.unwrap().sessions.len(), 1);
        conn.close_session(&root).await.unwrap();
        let fixture = OpenAiFixture::new(
            vec![("follow up".into(), REPLY)],
            AcpServerConnection::expected_session_id(),
        )
        .await;
        let mut restored = AcpServerConnection::new(config(), fixture).await;
        assert!(restored.load_session(&id, vec![]).await.is_err());
        restored.load_session(&root, vec![]).await.unwrap();
        wait_idle(&restored, &id, 1).await;
        let events = restored.events();
        let child: Vec<_> = events
            .iter()
            .filter(|n| n.session_id.0.as_ref() == id)
            .map(|n| &n.update)
            .collect();
        assert_eq!(
            child
                .iter()
                .filter(|u| matches!(u, SessionUpdate::SessionMessage(_)))
                .count(),
            1
        );
        assert_eq!(
            child
                .iter()
                .filter(|u| matches!(u, SessionUpdate::UserMessageChunk(_)))
                .count(),
            1
        );
        assert_eq!(
            child
                .iter()
                .filter(|u| matches!(u, SessionUpdate::AgentMessageChunk(_)))
                .count(),
            2
        );
        let follow = json!({"sessionId":root,"recipientSessionId":id,"clientMessageId":"u2","content":[{"type":"text","text":"continue"}]});
        send_custom(restored.cx(), "_glxy/agent/message", follow)
            .await
            .unwrap();
        wait_idle(&restored, &id, 2).await;
        assert!(
            restored
                .events()
                .iter()
                .filter(|n| n.session_id.0.as_ref() == id
                    && matches!(n.update, SessionUpdate::AgentMessageChunk(_)))
                .count()
                > 2
        );
        restored.delete_session(&root).await.unwrap();
    });
}

#[test]
fn nested_replay_and_steering_at_tool_boundary() {
    use glxy::session::team::Delivery;
    use glxy::session::SessionManager;
    use glxy::session::SessionType;
    use glxy::session::ThreadManager;
    run_test(async {
        let dir = tempfile::tempdir().unwrap();
        let sessions = SessionManager::new(dir.path().into());
        let db = ThreadManager::new(sessions.storage().clone());
        let root = db
            .create_thread(
                Some("Main".into()),
                None,
                Some(dir.path().display().to_string()),
            )
            .await
            .unwrap()
            .id;
        let a = db.create_child(&root, &root, "A").await.unwrap();
        let b = db.create_child(&root, &root, "B").await.unwrap();
        let c = db.create_child(&root, &b.child, "C").await.unwrap();
        for id in [&root, &a.child, &b.child, &c.child] {
            let kind = if id == &root {
                SessionType::Acp
            } else {
                SessionType::SubAgent
            };
            let session = sessions
                .create_session(dir.path().into(), id.clone(), kind)
                .await
                .unwrap();
            sessions
                .update(&session.id)
                .thread_id(Some(id.clone()))
                .apply()
                .await
                .unwrap();
            db.append_message(
                id,
                Some(&session.id),
                &glxy::conversation::message::Message::assistant().with_text(format!("saved {id}")),
            )
            .await
            .unwrap();
        }
        db.enqueue(
            &root,
            &a.child,
            &b.child,
            "first",
            "call the roster",
            Delivery::Queue,
        )
        .await
        .unwrap();
        db.enqueue(
            &root,
            "",
            &b.child,
            "second",
            "new turn only",
            Delivery::Queue,
        )
        .await
        .unwrap();
        db.enqueue(
            &root,
            &c.child,
            &b.child,
            "third",
            "adjust before inference",
            Delivery::Steer,
        )
        .await
        .unwrap();
        let tool = include_str!("test_data/openai_tool_call.txt")
            .replace("mcp-fixture__get_code", "list_peers");
        let arguments =
            json!({"recipient":a.child,"message":"peer reply","mode":"steer"}).to_string();
        let send_message = |arguments: String| {
            include_str!("test_data/openai_tool_call.txt")
                .replace("mcp-fixture__get_code", "send_message")
                .replace(
                    r#""arguments":"{}""#,
                    &format!(r#""arguments":{}"#, json!(arguments)),
                )
        };
        let fixture = OpenAiFixture::new(
            vec![
                ("call the roster".into(), tool.leak()),
                ("adjust before inference".into(), REPLY),
                ("new turn only".into(), REPLY),
                ("contact sibling".into(), send_message(arguments).leak()),
                (AGENT_TURN.into(), REPLY),
                (AGENT_TURN.into(), REPLY),
                (
                    "contact parent".into(),
                    send_message(
                        json!({"recipient":root,"message":"report ready","mode":"queue"})
                            .to_string(),
                    )
                    .leak(),
                ),
                (AGENT_TURN.into(), REPLY),
                (AGENT_TURN.into(), REPLY),
            ],
            AcpServerConnection::expected_session_id(),
        )
        .await;
        let mut conn = AcpServerConnection::new(
            TestConnectionConfig {
                data_root: dir.path().to_owned(),
                subagents: true,
                ..Default::default()
            },
            fixture,
        )
        .await;
        conn.load_session(&root, vec![]).await.unwrap();
        wait_idle(&conn, &b.child, 3).await;
        let updates = conn.events();
        for id in [&root, &a.child, &b.child, &c.child] {
            assert!(updates.iter().any(|n|n.session_id.0.as_ref()==id && matches!(&n.update,SessionUpdate::AgentMessageChunk(chunk) if matches!(&chunk.content,agent_client_protocol::v1::schema::ContentBlock::Text(t) if t.text==format!("saved {id}")))));
        }
        assert!(updates.iter().any(|n|n.session_id.0.as_ref()==b.child && matches!(&n.update,SessionUpdate::SubagentUpdate(u) if u.session_id.0.as_ref()==c.child)));
        assert_eq!(
            updates
                .iter()
                .filter(|n| matches!(n.update, SessionUpdate::SessionMessage(_)))
                .count(),
            4
        );
        let sid = db
            .get_thread(&b.child)
            .await
            .unwrap()
            .current_session_id
            .unwrap();
        let history = sessions
            .get_session(&sid, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        let inputs: Vec<_> = history
            .messages()
            .iter()
            .filter(|m| m.id.as_ref().is_some_and(|id| id.starts_with("in-")))
            .map(|m| m.as_concat_text().lines().last().unwrap().to_owned())
            .collect();
        assert_eq!(
            inputs,
            vec![
                "call the roster",
                "adjust before inference",
                "new turn only"
            ]
        );
        let request = json!({"sessionId":root,"recipientSessionId":b.child,"clientMessageId":"u3","mode":"steer","content":[{"type":"text","text":"contact sibling"}]});
        send_custom(conn.cx(), "_glxy/agent/message", request)
            .await
            .unwrap();
        wait_idle(&conn, &a.child, 2).await;
        wait_idle(&conn, &b.child, 4).await;
        let views: Vec<_> = conn
            .events()
            .into_iter()
            .filter_map(|n| match n.update {
                SessionUpdate::SessionMessage(m)
                    if serde_json::to_value(m.clone()).unwrap()["content"][0]["text"]
                        == "peer reply" =>
                {
                    Some(n.session_id.0.to_string())
                }
                _ => None,
            })
            .collect();
        assert_eq!(views, vec![b.child.clone(), a.child]);

        // A message to the idle root triggers a turn without session/prompt.
        let start = conn.events().len();
        let request = json!({"sessionId":root,"recipientSessionId":b.child,"clientMessageId":"u4","content":[{"type":"text","text":"contact parent"}]});
        send_custom(conn.cx(), "_glxy/agent/message", request)
            .await
            .unwrap();
        let sequence = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let notified = conn.next_update();
                let mut sequence = Vec::new();
                for n in conn
                    .events()
                    .into_iter()
                    .skip(start)
                    .filter(|n| n.session_id.0.as_ref() == root)
                {
                    match n.update {
                        SessionUpdate::SessionInfoUpdate(info) => {
                            if let Some(turn) = info
                                .meta
                                .as_ref()
                                .and_then(|meta| meta.get("glxy/mailTurn"))
                            {
                                sequence.push(turn["state"].as_str().unwrap().to_owned());
                            }
                        }
                        SessionUpdate::AgentMessageChunk(_) => sequence.push("chunk".to_owned()),
                        _ => {}
                    }
                }
                if sequence.last().is_some_and(|s| s == "idle") {
                    sequence.dedup();
                    break sequence;
                }
                notified.await;
            }
        })
        .await
        .unwrap();
        assert_eq!(sequence, ["running", "chunk", "idle"]);
    });
}
