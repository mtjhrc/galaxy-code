//! Server-side delivery boundary. The owner of a session chooses its runtime.
//! An ACP process can later implement this without changing client routing.
use super::*;
use glxy::session::team::Mail;

/// A single agent's turn driver. The broker owns serialization, identity,
/// transcript routing and the mailbox. Readiness must precede claiming mail.
#[async_trait::async_trait]
pub(super) trait AgentBackend: Send + Sync {
    async fn ready(&self, id: &str) -> Result<()>;
    async fn deliver(&self, mail: &Mail) -> Result<StopReason>;
}

pub(super) struct Native {
    pub server: std::sync::Weak<GlxyAcpAgent>,
    pub cx: crate::server::Endpoint,
}

#[async_trait::async_trait]
impl AgentBackend for Native {
    async fn ready(&self, id: &str) -> Result<()> {
        let server = self
            .server
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("session server closed"))?;
        server.get_session_agent(id, None).await?;
        Ok(())
    }

    async fn deliver(&self, mail: &Mail) -> Result<StopReason> {
        let server = self
            .server
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("session server closed"))?;
        Ok(server
            .run_turn(
                &self.cx,
                SessionId::new(mail.recipient.clone()),
                mail.input(),
            )
            .await?
            .stop_reason)
    }
}
