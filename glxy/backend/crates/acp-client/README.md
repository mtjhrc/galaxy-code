# galaxy-code-acp-client

The [TUI](../../../tui_frontend/tui/src/acp_session.rs) uses this crate to
connect to a running `glxy session` process over a Unix socket. The caller
supplies the socket path, client name and queue capacity in `AcpConnectArgs`.

## Connection lifecycle

1. [`AcpClient::connect`](src/glxy.rs) opens the socket and starts a worker.
   The worker sends `initialize` through SACP before processing queued commands.
   Socket and initialization timeouts are each ten seconds. Initialization
   failures arrive asynchronously as `AcpEvent::Disconnected`.
2. Call `request_handle()` to send typed requests and notifications. The TUI
   starts or loads a session, applies config options and sends prompts.
   Executor management uses the [SDK request types](../glxy-sdk/src/custom_requests.rs).
   A request returns its typed response or a `SacpRequestError`.
3. Keep consuming `next_event()` while requests are in flight. Both queues
   are bounded. A prompt may need a [permission decision](../../../docs/command_execution_approval_flow.md)
   before it can finish. Pass the event's request ID to
   `resolve_permission_request` to answer it.
4. Call `shutdown()` to stop the worker. The client drops the event receiver
   and aborts the worker if it fails to exit within the join timeout.

[`AcpEvent::SessionNotification`](src/lib.rs) carries an ACP notification
directly. The TUI currently adds its own turn lifecycle events around prompt
requests. See [ACP integration status](../../../docs/acp-migration.md) for
the remaining work.
