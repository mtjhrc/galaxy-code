//! Durable ownership and directed messages. A mailbox row and its transcript
//! views commit together. Inbox claims precede inference to prevent re-execution.
use super::ThreadManager;
use crate::conversation::message::Message;
use anyhow::ensure;
use anyhow::Result;
use serde::Deserialize;
use serde::Serialize;

pub(super) const SCHEMA: [&str; 5] = [
    "CREATE TABLE IF NOT EXISTS agent_delegates (
     child TEXT PRIMARY KEY,
     parent TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
     session TEXT UNIQUE NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
     title TEXT NOT NULL
 )",
    "CREATE INDEX IF NOT EXISTS delegates_by_parent ON agent_delegates(parent)",
    "CREATE TABLE IF NOT EXISTS agent_children (
     child TEXT PRIMARY KEY REFERENCES threads(id),
     root TEXT NOT NULL REFERENCES threads(id),
     parent TEXT NOT NULL REFERENCES threads(id),
     title TEXT NOT NULL
 )",
    "CREATE TABLE IF NOT EXISTS agent_mail (
     id TEXT PRIMARY KEY,
     root TEXT NOT NULL REFERENCES threads(id),
     sender TEXT NOT NULL,
     recipient TEXT NOT NULL REFERENCES threads(id),
     request TEXT NOT NULL,
     body TEXT NOT NULL,
     steer BOOLEAN NOT NULL,
     claimed BOOLEAN NOT NULL DEFAULT FALSE,
     UNIQUE(root,sender,request)
 )",
    "CREATE INDEX IF NOT EXISTS agent_inbox ON agent_mail(recipient,claimed)",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Child {
    pub child: String,
    pub parent: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub id: String,
    pub sender: String,
    pub recipient: String,
    pub body: String,
}
pub enum Delivery {
    Queue,
    Steer,
}
impl Mail {
    pub fn input(&self) -> Message {
        let text = if self.sender.is_empty() {
            self.body.clone()
        } else {
            format!("[Message from agent {}. Use send_message to reply to this agent when finished.]\n{}",self.sender,self.body)
        };
        Message::user().with_text(text).with_id(self.incoming())
    }
    pub fn incoming(&self) -> String {
        format!("in-{}", self.id)
    }
    pub fn outgoing(&self) -> String {
        format!("out-{}", self.id)
    }
}

impl ThreadManager {
    /// One-shot delegates have a transcript but no inbox or resumable runtime.
    pub async fn record_delegate(&self, parent: &str, session: &str, title: &str) -> Result<Child> {
        let child = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO agent_delegates(child,parent,session,title) VALUES (?,?,?,?)")
            .bind(&child)
            .bind(parent)
            .bind(session)
            .bind(title)
            .execute(self.storage.pool().await?)
            .await?;
        Ok(Child {
            child,
            parent: parent.into(),
            title: title.into(),
        })
    }

    pub async fn delegates(&self, root: &str) -> Result<Vec<(Child, String)>> {
        let rows = sqlx::query_as::<_, (String,String,String,String)>(
            "SELECT child,parent,title,session FROM agent_delegates
             WHERE parent=? OR parent IN (SELECT child FROM agent_children WHERE root=?) ORDER BY rowid",
        ).bind(root).bind(root).fetch_all(self.storage.pool().await?).await?;
        Ok(rows
            .into_iter()
            .map(|(child, parent, title, session)| {
                (
                    Child {
                        child,
                        parent,
                        title,
                    },
                    session,
                )
            })
            .collect())
    }

    pub async fn children(&self, root: &str) -> Result<Vec<Child>> {
        let rows = sqlx::query_as::<_, (String, String, String)>(
            "SELECT child,parent,title FROM agent_children WHERE root=? ORDER BY rowid",
        )
        .bind(root)
        .fetch_all(self.storage.pool().await?)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(child, parent, title)| Child {
                child,
                parent,
                title,
            })
            .collect())
    }
    pub async fn is_child(&self, id: &str) -> Result<bool> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_children WHERE child=?)")
                .bind(id)
                .fetch_one(self.storage.pool().await?)
                .await?,
        )
    }
    pub async fn create_child(&self, root: &str, parent: &str, title: &str) -> Result<Child> {
        let mut tx = self
            .storage
            .pool()
            .await?
            .begin_with("BEGIN IMMEDIATE")
            .await?;
        let valid: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS(SELECT 1 FROM agent_children WHERE child=?)
            AND (?=? OR EXISTS(SELECT 1 FROM agent_children WHERE child=? AND root=?))
            AND (SELECT count(*) FROM agent_children WHERE root=?) < 32",
        )
        .bind(root)
        .bind(parent)
        .bind(root)
        .bind(parent)
        .bind(root)
        .bind(root)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(valid, "unavailable parent or team size limit reached");
        let child = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO threads (id,name,user_set_name) VALUES (?,?,TRUE)")
            .bind(&child)
            .bind(title)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO agent_children(child,root,parent,title) VALUES (?,?,?,?)")
            .bind(&child)
            .bind(root)
            .bind(parent)
            .bind(title)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Child {
            child,
            parent: parent.into(),
            title: title.into(),
        })
    }
    /// An empty sender denotes the authenticated client. Peer IDs come from the server.
    pub async fn enqueue(
        &self,
        root: &str,
        sender: &str,
        recipient: &str,
        request: &str,
        body: &str,
        delivery: Delivery,
    ) -> Result<(Mail, bool)> {
        let steer = matches!(delivery, Delivery::Steer);
        ensure!(
            sender != recipient
                && !recipient.is_empty()
                && !body.trim().is_empty()
                && body.len() <= 65536
                && !request.is_empty()
                && request.len() <= 256,
            "invalid message, recipient or request ID"
        );
        let mut tx = self
            .storage
            .pool()
            .await?
            .begin_with("BEGIN IMMEDIATE")
            .await?;
        for id in [sender, recipient] {
            if id == root || id.is_empty() {
                continue;
            }
            let member: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM agent_children WHERE child=? AND root=?)",
            )
            .bind(id)
            .bind(root)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(member, "agent outside team");
        }
        if let Some((id, to, text, original)) = sqlx::query_as::<_, (String, String, String, bool)>(
            "SELECT id,recipient,body,steer
            FROM agent_mail WHERE root=? AND sender=? AND request=?",
        )
        .bind(root)
        .bind(sender)
        .bind(request)
        .fetch_optional(&mut *tx)
        .await?
        {
            ensure!(
                to == recipient && text == body && steer == original,
                "message ID reused with different content"
            );
            return Ok((
                Mail {
                    id,
                    sender: sender.into(),
                    recipient: to,
                    body: text,
                },
                false,
            ));
        }
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_mail WHERE recipient=? AND claimed=FALSE",
        )
        .bind(recipient)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(pending < 32, "recipient inbox full");
        let mail = Mail {
            id: uuid::Uuid::new_v4().to_string(),
            sender: sender.into(),
            recipient: recipient.into(),
            body: body.into(),
        };
        sqlx::query(
            "INSERT INTO agent_mail(id,root,sender,recipient,request,body,steer)
             VALUES(?,?,?,?,?,?,?)",
        )
        .bind(&mail.id)
        .bind(root)
        .bind(sender)
        .bind(recipient)
        .bind(request)
        .bind(body)
        .bind(steer)
        .execute(&mut *tx)
        .await?;
        let msg = Message::user().with_text(body);
        for (target, id) in [(sender, mail.outgoing()), (recipient, mail.incoming())] {
            if target.is_empty() {
                continue;
            }
            sqlx::query(
                "INSERT INTO thread_messages
                    (thread_id,message_id,role,content_json,created_timestamp,metadata_json)
                 VALUES(?,?,'user',?,?,?)",
            )
            .bind(target)
            .bind(id)
            .bind(serde_json::to_string(&msg.content)?)
            .bind(msg.created)
            .bind(serde_json::to_string(&msg.metadata)?)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok((mail, true))
    }
    /// Atomically take the earliest eligible message. Never claim a queued turn mid-inference.
    pub async fn claim_mail(&self, recipient: &str, boundary: Boundary) -> Result<Option<Mail>> {
        let row = sqlx::query_as::<_, (String, String, String)>(
            "UPDATE agent_mail SET claimed=TRUE WHERE rowid=(
                 SELECT rowid FROM agent_mail
                 WHERE recipient=? AND claimed=FALSE AND (steer OR ?)
                 ORDER BY rowid LIMIT 1
             ) RETURNING id,sender,body",
        )
        .bind(recipient)
        .bind(matches!(boundary, Boundary::BetweenTurns))
        .fetch_optional(self.storage.pool().await?)
        .await?;
        Ok(row.map(|(id, sender, body)| Mail {
            id,
            sender,
            recipient: recipient.into(),
            body,
        }))
    }
    pub async fn team_mail(&self, root: &str) -> Result<Vec<Mail>> {
        let rows = sqlx::query_as::<_, (String, String, String, String)>(
            "SELECT id,sender,recipient,body FROM agent_mail WHERE root=? ORDER BY rowid",
        )
        .bind(root)
        .fetch_all(self.storage.pool().await?)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, sender, recipient, body)| Mail {
                id,
                sender,
                recipient,
                body,
            })
            .collect())
    }
}

pub enum Boundary {
    BeforeInference,
    BetweenTurns,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionManager;
    use pretty_assertions::assert_eq;

    #[tokio::test]
    async fn delegates_survive_reopen_until_their_team_is_deleted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let sessions = SessionManager::new(dir.path().into());
        let db = ThreadManager::new(sessions.storage().clone());
        let root = db.create_thread(None, None, None).await?.id;
        let other = db.create_thread(None, None, None).await?.id;
        let mut history = vec![];
        for _ in 0..2 {
            let session = sessions
                .create_session(
                    dir.path().into(),
                    "Chapter".into(),
                    crate::session::SessionType::SubAgent,
                )
                .await?;
            sessions
                .add_message(&session.id, &Message::assistant().with_text("Done"))
                .await?;
            let child = db.record_delegate(&root, &session.id, "Chapter").await?;
            history.push((child, session.id));
        }
        let reopened = ThreadManager::new(SessionManager::new(dir.path().into()).storage().clone());
        assert_eq!(reopened.delegates(&root).await?, history);
        assert!(reopened.delegates(&other).await?.is_empty());
        assert!(reopened.children(&root).await?.is_empty());
        reopened.delete_thread(&root).await?;
        assert!(db.delegates(&root).await?.is_empty());
        for (_, session) in history {
            assert!(sessions.get_session(&session, true).await.is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn delayed_input_resumes_after_the_tool_turn() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manager = SessionManager::new(dir.path().into());
        let session = manager
            .create_session(
                dir.path().into(),
                "child".into(),
                crate::session::SessionType::SubAgent,
            )
            .await?;
        let mut prior = Message::assistant().with_text("finished").with_id("prior");
        prior.created = 20;
        let mut queued = Message::user().with_text("next").with_id("queued");
        queued.created = 10;
        manager.add_message(&session.id, &prior).await?;
        manager.add_message(&session.id, &queued).await?;
        let resumed = manager
            .get_session(&session.id, true)
            .await?
            .conversation
            .unwrap();
        assert_eq!(resumed.messages(), &[prior, queued]);
        Ok(())
    }

    #[tokio::test]
    async fn sibling_mail_steers_first_and_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let open = || ThreadManager::new(SessionManager::new(dir.path().into()).storage().clone());
        let db = open();
        let root = db.create_thread(None, None, None).await.unwrap().id;
        let a = db.create_child(&root, &root, "A").await.unwrap();
        let b = db.create_child(&root, &root, "B").await.unwrap();
        let c = db.create_child(&root, &b.child, "C").await.unwrap();
        let other = db.create_thread(None, None, None).await.unwrap().id;
        assert!(db
            .enqueue(&root, &a.child, &other, "x", "forbidden", Delivery::Queue)
            .await
            .is_err());
        assert!(db.create_child(&other, &a.child, "outside").await.is_err());
        let (queued, _) = db
            .enqueue(&root, &a.child, &b.child, "a", "later", Delivery::Queue)
            .await
            .unwrap();
        let (steer, _) = db
            .enqueue(&root, "", &b.child, "b", "now", Delivery::Steer)
            .await
            .unwrap();
        assert!(db
            .enqueue(&root, "", &b.child, "b", "now", Delivery::Queue)
            .await
            .is_err());
        let (nested, _) = db
            .enqueue(&root, &b.child, &c.child, "c", "nested", Delivery::Queue)
            .await
            .unwrap();
        drop(db);
        let db = open();
        assert_eq!(
            db.children(&root).await.unwrap(),
            vec![a.clone(), b.clone(), c.clone()]
        );
        assert_eq!(
            db.claim_mail(&b.child, Boundary::BeforeInference)
                .await
                .unwrap(),
            Some(steer)
        );
        assert_eq!(
            db.claim_mail(&b.child, Boundary::BeforeInference)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            db.claim_mail(&b.child, Boundary::BetweenTurns)
                .await
                .unwrap(),
            Some(queued)
        );
        assert_eq!(
            db.claim_mail(&c.child, Boundary::BetweenTurns)
                .await
                .unwrap(),
            Some(nested)
        );
        assert_eq!(
            db.claim_mail(&c.child, Boundary::BetweenTurns)
                .await
                .unwrap(),
            None
        );
        db.delete_thread(&root).await.unwrap();
        assert!(db.get_thread(&c.child).await.is_err());
        assert!(db.team_mail(&root).await.unwrap().is_empty());
    }
}
