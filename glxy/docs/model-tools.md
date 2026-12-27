# Model tools and attaching external executors

Design proposal. Today Galaxy can [connect to a running executor](../../docs/config.md#executors)
through the TUI. Give the agent the same ability in its current session.

**The external tool owns the environment. Galaxy owns the connection.**
The only shared contract is a Unix stream socket speaking the Galaxy
executor protocol. The tool can create a VM, start a container, or forward
a socket from an existing machine. Galaxy needs no provider integration.

## What the model sees

Suppose an external MCP tool can prepare a Linux checkout. Its name, arguments
and result format below are illustrative. A CLI running on an existing
executor could also do the setup if it can expose a socket to the server.

```text
sandbox__create(project="example")
  sandbox="vm42"  uri="unix:///run/user/1000/labs/vm42.sock"  root="/work"

connect_executor(name="linux", uri="unix:///run/user/1000/labs/vm42.sock", root="/work")
  executor="e2"  name="linux"  root="/work"  state="ready"

shell(executor="e2", command="cargo test --offline", yield_ms=1000)
  e2  running  process=p7
read(executor="e1", path="Cargo.toml")
process_read(process="p7", cursor=0, wait_ms=5000)
  e2  exited  exit_code=0  next_cursor=824  ...output...

disconnect_executor(executor="e2")
  e2  disconnected
sandbox__destroy(sandbox="vm42")
  vm42  destroyed
```

The agent can skip creation and destruction entirely for a socket supplied
by the user. It can disconnect and reconnect to a still-running environment.
A new connection gets a fresh ID. Neither operation changes the workstation
target. One set of coding tools serves all connected machines.

## Where the socket lives

```text
model ── external tool call ──► sandbox manager ──► VM lifecycle
  │
  └── connect_executor ──► Galaxy session server
                             │
                             └── Unix socket ──► external forwarder
                                                    │ persistent tunnel
                                                    ▼
                                               glxy executor in VM
```

The URI is resolved **on the session server**. A socket inside the guest,
on the TUI machine, or on another executor is only usable if the server
can reach it. For a VM, the external tool can start
`glxy executor --listen unix:///run/glxy.sock` inside the guest and forward
that stream to a private socket on the session host. A local executor can
listen directly. Returning a path in a tool result passes no file descriptor
and creates no tunnel. A remote-only tool without a host-side relay cannot
satisfy this contract by returning its own local path.

The model explicitly requests the connection. Galaxy never treats arbitrary
tool output as an instruction to connect. No special MCP result schema,
callback into ACP or access to the session control socket is required.

## Choose the tool set

The backend resolves a profile for the **actual provider and model of each
inference**. Use explicit backend configuration keyed by provider and raw
model ID, then a provider default, then a documented minimal profile for
providers known to support tools. If tool calling is unavailable, send no
tools. Report invalid profiles and unresolved capabilities explicitly.
Keep model names out of source code. Start with two profiles and measure
them on the same tasks before adding more.

| Operation | Compact profile | Terminal profile |
| --- | --- | --- |
| Inspect | `read`, `list_files`, `search` | `read`, `shell` |
| Modify | `edit` (unique replacement), `write` | `apply_patch` |
| Run | `shell` with bounded wait and output | `shell` with yield, `process_read`, `process_write`, `process_stop` |
| Connections | `list_executors`, `connect_executor`, `disconnect_executor` when applicable | Same |
| Optional | `analyze`, `list_skills`, `list_agents` | Same |

Use compact as the minimal profile. For a read-only review, expose the
inspection tools from compact to either profile and remove unrestricted
shell and mutation operations. Enforce restrictions in the executor
environment too. A writable shell can edit files even if `edit` is hidden.
Keep `workdir` per command and paths relative to a reported workspace root.
Omit mutable `cwd` from these profiles to avoid races between parallel calls.

Treat editing format, interactive process support, optional tools and
parallel calls as separate settings. A model that handles patches well
may still need serial calls. Only advertise interactive execution when the
whole process lifecycle works. Serialize mutations to the same workspace
by default. A dependency on a tool result requires another model step.

Build the visible list at the boundary where the agent combines executor,
platform, frontend and MCP tools. Filter by visibility, mode, permissions,
profile and available implementations. Preserve approved non-executor tools
in executor-less sessions. An external sandbox tool follows the
same selection rules as any other extension. Grant delegation, connection
management and sandbox creation independently. A subagent can receive a
subset of executor IDs without permission to attach new ones.

- Expose inventory and permitted connection tools even with **zero connected
  executors**. A session can start with just an MCP tool and connection
  access. Show disconnect when there is a target the agent can detach.
- Offer a coding operation if at least one ready, authorized target supports
  it. List capabilities per target. Recheck the selected target at dispatch.
  Keep target IDs out of tool names, descriptions and schema enums.
- Require `executor` for every targeted call, including reads and discovery,
  even with one machine. Return the target ID with every result. Keep a
  compact inventory in turn context so a model can start work immediately.
  Process handles already identify their target.
- Keep stable ordering and derive schemas and argument parsing from the same
  types. Apply the same selection to prompt instructions, planning, tool
  counts and provider requests. Reject hidden calls even if an earlier
  message mentioned the tool. A model change cannot grant permissions.

## Executor contract

| Call | Contract |
| --- | --- |
| `list_executors()` | Return session-visible IDs, names, roots, operations and detach permissions. An empty list is valid. |
| `connect_executor(name, uri, root)` | Connect to an authorized Unix socket, initialize the executor and validate the absolute root in its filesystem. Return a ready session-local ID. Reject duplicate names. |
| `disconnect_executor(executor)` | Revoke the session attachment and close its connection. Only allow agent-managed attachments by default. Report any interrupted processes. |
| `shell(executor, command, workdir?, timeout_secs?, yield_ms?, tty?)` | Yield returns a process handle while execution continues. A hard timeout terminates the process. Report exit, truncation and termination separately. |
| `process_read(process, cursor, wait_ms?)` | Return bounded output, next cursor and state. Report lost output explicitly. |
| `process_write(process, input)`, `process_stop(process)` | Send input to an interactive process or terminate it. Bind handles to session, executor incarnation and process. |

A display name can be reused. An executor ID cannot. Replacing a connection
revokes its old ID, working directory, pending approvals and process handles.
A stale call fails with `executor_gone` and an invitation to refresh inventory.
Never retry on another machine. Reject an unsupported operation before any
I/O. If a connection drops after submission, report an unknown outcome
unless the backend can establish what happened.

## Authority and failure handling

- Treat a socket path as a request to use the server's local privileges.
  Accept absolute Unix socket URIs only. Before dialing, require user
  approval through ACP for the exact endpoint, label and root unless
  backend policy already permits the endpoint. Display where the socket
  will be opened. Restrict unattended access to private directories
  controlled by trusted launchers. Reject path traversal and symlink
  escapes. Never grant blanket access to host sockets. A successful
  protocol handshake alone does not establish trust.
- Use the existing [Unix client](../backend/crates/glxy-acp/src/tool_router/config.rs)
  with bounded connect and initialize timeouts. Verify the root through
  executor filesystem RPC. The root sets the working directory. The environment enforces the security
  boundary. Route files directly to that executor without ACP mounts.
  Reject a failed handshake or invalid root without publishing a target.
- Keep agent attachments private to the calling session. Check names again
  at insertion to handle concurrent connects. On transport loss, remove
  the target from routing and refresh inventory. Never silently reopen a
  path that may now point to a different machine.
- On session close, close owned connections. The external tool handles
  resource expiry, tunnel teardown, billing and VM destruction, including
  abandoned environments after failed connects. Report failed cleanup
  separately. A disconnect says nothing about whether a VM is still running.
- Attachment transfers no files or credentials. If the task requires local
  edits in the VM, use an explicitly authorized external sync operation
  and identify the revision tested. Matching paths imply no shared storage.

## Implementation sequence

1. **Fix routing and visibility first.** [Session setup](../backend/crates/glxy-acp/src/server.rs)
   currently copies global handles and builds session-specific filesystem
   routes. Share the live session registry between the model tools and
   session-aware ACP inventory. Keep server-configured targets distinct
   from private attachments. The current ACP connect handler writes to the
   server registry and replaces names, so extract the connection logic and
   pass the intended scope explicitly. Build ACP filesystem routes per
   client. Make `/executors`
   report that same view through ACP. Scope skill instructions to their target.
   Fix the [schema gaps](../../ACP_DELEGATION_TODO.md#executor-access),
   including the unlisted `read` handler. Key working directories by ID and
   initialize guest paths from the guest root.
2. **Select and refresh tools.** Split connection dispatch from the
   [router's](../backend/crates/glxy-acp/src/tool_router/mod.rs) initial
   handle lookup. Its empty-registry branch currently returns no tools.
   On registry, profile, policy or capability changes, advance a revision.
   Invalidate the [extension cache](../backend/crates/glxy/src/agents/extension_manager.rs)
   when definitions change. Check the revision before each provider request
   in the [reply loop](../backend/crates/glxy/src/agents/agent.rs) and rebuild
   [tools and prompt](../backend/crates/glxy/src/agents/reply_parts.rs)
   together when needed. Refresh inventory separately for state-only changes.
   Validate dispatch against both the offered set and current authorization.
3. **Prove attachment with a Unix socket.** Start a real executor outside
   Galaxy's session server. Attach from an empty session, run two commands
   and read a file across model steps. Disconnect and reconnect to the same
   listener. Repeat with an externally forwarded socket without changing
   Galaxy. Reuse the [process RPCs](../backend/crates/executor-protocol/src/protocol.rs)
   for the terminal profile once cancellation, output retention and cleanup
   are covered.
4. **Evaluate profile choices.** Run the same tasks per model with each
   supported profile. Record completion, malformed calls, edit retries,
   tool tokens and latency. Treat wrong-target execution, permission bypass
   and cross-session access as release blockers regardless of completion rate.

### Acceptance cases

- Connect from zero, use tools on the very next inference in the same reply,
  then remove the last target. Inventory remains available for another connection.
- Run commands on two machines with identical paths and different contents.
  Disconnect one during approval and reuse its label. No old call reaches
  the replacement. No guest read reaches the client filesystem.
- Switch profiles while a process is running. Keep server-side cancellation
  and cleanup available even when the new model cannot interact with it.
  A denied file remains denied through both patch and replacement tools.
- Race two connections with one name. Try another session's attachment
  ID, a denied socket, a non-executor listener and a missing guest root.
  Verify no unauthorized connection attempt or partial registration.
- Drop the forwarder mid-command. Verify the target becomes unavailable
  and the harness makes no assumption about the VM or command outcome.

## Other harnesses

- [OpenCode](https://opencode.ai/docs/tools/#patch) selects patch or
  edit/write by model while sharing edit permissions.
  [Codex model metadata](https://github.com/openai/codex/blob/main/codex-rs/models-manager/src/model_info.rs)
  separates shell and patch formats. Both inform the profile design.
- [Claude Code](https://code.claude.com/docs/en/tools-reference) separates
  delegation and worktree management. Its [MCP tool search](https://code.claude.com/docs/en/mcp#scale-with-mcp-tool-search)
  is worth considering if optional extensions dominate the prompt.
- [Daytona MCP](https://www.daytona.io/docs/mcp/#available-tools) exposes
  sandbox management alongside process and file tools.
  [Deep Agents](https://docs.langchain.com/oss/python/deepagents/sandboxes#lifecycle-and-scoping)
  describes sandbox ownership and lifetime. Galaxy needs to preserve several
  simultaneous targets within one session.
