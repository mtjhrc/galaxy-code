//! ACP client for the glxy session server over a Unix socket.

mod glxy;

use std::error::Error;
use std::fmt;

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
/// These are NOT SACP protocol messages — they are produced by the TUI's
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
    /// A real SACP notification from the backend (agent message chunks,
    /// tool calls, user message replay, etc.).
    SessionNotification(sacp::schema::SessionNotification),
    /// A TUI-synthesized turn lifecycle event (turn started / completed).
    TurnLifecycle(TurnLifecycleEvent),
    PermissionRequest(AcpPermissionRequest),
    ServerRequest(ServerRequest),
    Disconnected {
        message: String,
    },
}

/// Error returned when a typed SACP request fails.
#[derive(Debug)]
pub enum SacpRequestError {
    /// The mpsc channel to the worker task is closed.
    ChannelClosed,
    /// The SACP protocol returned an error.
    Sacp(sacp::Error),
}

impl fmt::Display for SacpRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChannelClosed => write!(f, "SACP client channel is closed"),
            Self::Sacp(err) => write!(f, "SACP request failed: {err}"),
        }
    }
}

impl Error for SacpRequestError {}
