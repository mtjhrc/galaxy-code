use galaxy_code_executor_client::ExecServerClient;

use super::fs_router::FsRouter;

/// A connected executor together with its routing configuration.
pub struct ExecutorHandle {
    /// Unique name used as identifier and display label.
    pub name: String,
    /// URI this executor was connected to (e.g. `unixstream:///path`).
    pub uri: String,
    /// JSON-RPC client connected to this executor.
    pub client: ExecServerClient,
    /// Filesystem routing rules for this executor (supplied by the ACP client).
    pub(crate) fs_router: FsRouter,
}
