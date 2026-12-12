# galaxy-code-acp-client

The [TUI](../../../tui_frontend/tui/src/acp_session.rs) uses this crate to
connect to a running `glxy session` process over a Unix socket. The caller
supplies the socket path, client name, version and event queue capacity in `AcpConnectArgs`.

## Connection lifecycle

1. [`AcpClient::connect`](src/glxy.rs) opens the socket and starts a worker.
   It sends `initialize` and verifies ACP v1 before returning a client.
   Socket and initialization timeouts are each ten seconds. Connection
   and initialization errors return directly to the caller.
2. Call `request_handle()` to send typed SDK requests. The handle checks
   advertised capabilities before listing or loading sessions. Executor
   operations use [project request types](../glxy-sdk/src/custom_requests.rs).
   Use `cancel_session()` to interrupt a prompt and cancel pending permissions.
3. Keep consuming `next_event()` while requests are in flight. The event queue
   is bounded. A prompt may need a [permission decision](../../../docs/command_execution_approval_flow.md)
   before it can finish. Pass the event's request ID to
   `resolve_permission_request` to answer it.
4. Call `shutdown()` to stop the worker. The client drops the event receiver
   and aborts the worker if it fails to exit within the join timeout.

[`AcpEvent::SessionNotification`](src/lib.rs) carries an ACP notification
directly. The TUI currently adds its own turn lifecycle events around prompt
requests. See [ACP integration status](../../../docs/acp-migration.md) for
the remaining work.
