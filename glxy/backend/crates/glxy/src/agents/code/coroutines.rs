//! A paused worker owns its Python stack. Only its session can consume its
//! capability, once. Dropping the agent or expiring a pause kills the child.
use super::Worker;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;
use uuid::Uuid;

const TTL: Duration = Duration::from_secs(600);
const MAX_PAUSED: usize = 4;

struct Pause {
    session: String,
    worker: Worker,
    deadline: Instant,
}

#[derive(Default)]
pub(in crate::agents) struct Coroutines {
    pauses: Arc<Mutex<HashMap<String, Pause>>>,
}

impl Coroutines {
    pub(super) async fn park(&self, session: &str, worker: Worker) -> Result<String> {
        let mut pauses = self.pauses.lock().await;
        let now = Instant::now();
        pauses.retain(|_, pause| pause.deadline > now);
        ensure!(
            pauses.len() < MAX_PAUSED,
            "Too many paused scripts. Resume or cancel one first."
        );
        let id = Uuid::new_v4().to_string();
        let deadline = now + TTL;
        pauses.insert(
            id.clone(),
            Pause {
                session: session.to_owned(),
                worker,
                deadline,
            },
        );
        let weak = Arc::downgrade(&self.pauses);
        let key = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            if let Some(pauses) = weak.upgrade() {
                pauses.lock().await.remove(&key);
            }
        });
        Ok(id)
    }

    pub(super) async fn take(&self, session: &str, id: &str) -> Result<Worker> {
        let mut pauses = self.pauses.lock().await;
        pauses
            .get(id)
            .filter(|p| p.session == session && p.deadline > Instant::now())
            .context("Unknown, expired or already used coroutine ID")?;
        Ok(pauses.remove(id).context("Missing paused worker")?.worker)
    }
}
