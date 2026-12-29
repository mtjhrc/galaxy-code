# Command approval and execution

The session server decides which tool calls need approval. The TUI collects
the decision over ACP. A separate executor runs approved shell commands.

## When a tool needs approval

The [executor permission check](../backend/crates/glxy-acp/src/tool_router/permissions.rs)
looks up the live connection by ID. User attachments start in **Ask every
time**. For a model attachment the user chooses the policy in the connection
prompt. In Ask mode the server sends an ACP `session/request_permission` request for
each operation, including reads. The TUI displays the operation and target.
Cancellation, rejection or disconnection prevents dispatch.

Use `/permissions` to enable **Allow all** for a trusted executor. The grant
ends when that connection closes. Model requests to attach or detach an
executor still require confirmation. Static MCP actions use separate
[backend rules](../../docs/config.md#sessions-without-executors).

## Where the command runs

For the `executor-tools` extension, the [tool router](../backend/crates/glxy-acp/src/tool_router/mod.rs)
selects the live executor by ID. The
[RPC backend](../backend/crates/glxy-acp/src/tool_router/backend.rs) sends
the shell request to the [executor](../backend/crates/executor/src/server/process_handler.rs).
The session server streams tool updates back through ACP.

- Each connection starts in its attachment root. The model's `cd` tool and
  the user's `/cd NAME PATH` change the working directory for later calls.
- A transfer requests one approval covering both sides if either side uses
  Ask. No endpoint opens until the user approves.
- Shell commands run in that directory unless the call passes `workdir`.
  Relative paths in the other executor tools resolve against it. Paths
  name the executor's filesystem, and `~` is not expanded.
- Commands inherit the executor process's environment. The session server
  adds only `PAGER=cat` and `GIT_PAGER=cat`.
- An empty session offers executor inventory and connection tools.
  Attaching or detaching updates the tool list for the next model request.
- For mapped paths, the [filesystem router](../backend/crates/glxy-acp/src/tool_router/fs_router.rs)
  can try a filesystem-capable ACP client first and use the executor if that
  request fails. Shell commands always go to the executor.
- Approval controls dispatch. The executor process's permissions and runtime
  environment determine what the command can access. Running the executor
  directly gives commands the access of the account running it.
