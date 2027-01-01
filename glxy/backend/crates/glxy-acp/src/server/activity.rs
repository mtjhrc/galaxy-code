//! Coalesce simultaneous permission prompts into one ACP activity transition.
use super::*;
use agent_client_protocol::v1::schema::RequiresActionStateUpdate;
use agent_client_protocol::v1::schema::RunningStateUpdate;
use agent_client_protocol::v1::schema::StateUpdate;
use glxy::session::team::Child;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

pub(crate) struct Activity {
    pub(super) member: Child,
    cx: crate::server::Endpoint,
    approvals: AtomicUsize,
}
pub(crate) struct Approval(Arc<Activity>);

impl Activity {
    pub(super) fn new(member: Child, cx: crate::server::Endpoint) -> Self {
        Self {
            member,
            cx,
            approvals: AtomicUsize::new(0),
        }
    }
    pub(crate) fn approval(self: &Arc<Self>) -> Result<Approval, agent_client_protocol::Error> {
        let guard = Approval(self.clone());
        if self.approvals.fetch_add(1, Ordering::Relaxed) == 0 {
            broker::announce(
                &self.cx,
                &self.member,
                Some(StateUpdate::RequiresAction(RequiresActionStateUpdate::new())),
            )?;
        }
        Ok(guard)
    }
}
impl Drop for Approval {
    fn drop(&mut self) {
        if self.0.approvals.fetch_sub(1, Ordering::Relaxed) == 1 {
            if let Err(e) = broker::announce(
                &self.0.cx,
                &self.0.member,
                Some(StateUpdate::Running(RunningStateUpdate::new())),
            ) {
                warn!(%e,"could not publish resumed agent activity");
            }
        }
    }
}
