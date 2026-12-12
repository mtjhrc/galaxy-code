//! ACP client for the glxy session server over a Unix socket.

mod glxy;

pub use crate::glxy::AcpClient;
pub use crate::glxy::AcpConnectArgs;
pub use crate::glxy::AcpPermissionDecision;
pub use crate::glxy::AcpPermissionRequest;
pub use crate::glxy::AcpRequestHandle;
use galaxy_code_acp_protocol::ServerRequest;
use galaxy_code_acp_protocol::Turn;

pub const DEFAULT_CHANNEL_CAPACITY: usize = 64;

/// TUI-synthesized turn lifecycle events.
///
/// These are NOT ACP protocol messages — they are produced by the TUI's
/// `send_prompt` method to bracket the prompt request/response cycle.
/// The backend does not send these; the TUI creates them so the ChatWidget
/// knows when a turn starts and ends.
#[derive(Debug, Clone)]
pub enum TurnLifecycleEvent {
    Started(Turn),
    Completed(Turn),
}

#[derive(Debug, Clone)]
pub enum AcpEvent {
    Lagged {
        skipped: usize,
    },
    /// A real ACP notification from the backend (agent message chunks,
    /// tool calls, user message replay, etc.).
    SessionNotification(agent_client_protocol::v1::schema::SessionNotification),
    /// A TUI-synthesized turn lifecycle event (turn started / completed).
    TurnLifecycle(TurnLifecycleEvent),
    PermissionRequest(AcpPermissionRequest),
    ServerRequest(ServerRequest),
    Disconnected {
        message: String,
    },
}
