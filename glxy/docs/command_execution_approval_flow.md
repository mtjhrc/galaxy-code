# Command approval and execution

The session server decides which tool calls need approval. The TUI collects
the decision over ACP. A separate executor runs approved shell commands.

## When a tool needs approval

1. The [agent loop](../backend/crates/glxy/src/agents/agent.rs) inspects tool
   requests. For each call requiring approval,
   [`handle_approval_tool_requests`](../backend/crates/glxy/src/agents/tool_execution.rs)
   registers a receiver keyed by the tool request ID, emits a confirmation
   request and waits for the decision.
2. The [session server](../backend/crates/glxy-acp/src/server.rs) sends
   `session/request_permission` over the Unix socket. The
   [ACP client](../backend/crates/acp-client/src/glxy.rs) saves the responder
   and emits `AcpEvent::PermissionRequest` with a local request ID.
3. The [TUI adapter](../tui_frontend/tui/src/app/acp_adapter.rs) opens an
   approval prompt. The [app](../tui_frontend/tui/src/app.rs) uses that local
   ID to resolve the pending request. A request whose arguments carry a
   `command` is shown as that command. Any other tool is shown by its name
   and arguments, so a file write never looks like a shell command. The
   default prompt offers approval for this call or cancellation. The server also supports persistent
   per-tool decisions, which can affect later sessions.
4. The server forwards the result to `Agent::handle_confirmation`. A failed
   permission response, cancellation or rejection prevents dispatch.
   An allow decision releases the call to its registered extension.

## Where the command runs

For the `executor-tools` extension, the [tool router](../backend/crates/glxy-acp/src/tool_router/mod.rs)
selects the named executor or the session default. The
[RPC backend](../backend/crates/glxy-acp/src/tool_router/backend.rs) sends
the shell request to the [executor](../backend/crates/executor/src/server/process_handler.rs).
The session server streams tool updates back through ACP.

- Each executor starts in the session's working directory. The `cwd` tool
  shows it or moves one executor for the rest of the session. The
  [working directory state](../backend/crates/glxy-acp/src/tool_router/working_dir.rs)
  is kept in memory and added to the model's per-turn context after a change.
- Shell commands run in that directory unless the call passes `workdir`.
  Relative paths in the other executor tools resolve against it. Paths
  name the executor's filesystem, and `~` is not expanded.
- Commands inherit the executor process's environment. The session server
  adds only `PAGER=cat` and `GIT_PAGER=cat`.
- With no connected executors, the router advertises no tools. The server
  copies its executor registry when setting up a session. Start a new session
  to pick up connections or disconnections made after setup.
- For mapped paths, the [filesystem router](../backend/crates/glxy-acp/src/tool_router/fs_router.rs)
  can try a filesystem-capable ACP client first and use the executor if that
  request fails. Shell commands always go to the executor.
- Approval controls dispatch. The executor process's permissions and runtime
  environment determine what the command can access. Running the executor
  directly gives commands the access of the account running it.
