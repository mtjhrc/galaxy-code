# Model tools and attaching external executors

Design proposal. Today Galaxy can [connect to a running executor](../../docs/config.md#executors)
through the TUI. Give the agent the same ability in its current session.

**The agent uses its existing shell to build the environment.** It can
run Podman, boot QEMU or invoke a launcher built with libkrun. The only
Galaxy-specific step is attaching a Unix stream socket that speaks the
executor protocol. There is no sandbox API to implement.

## Example with rootless Podman

Assume executor `e1` runs on a remote workstation. Only that workstation
can see the container socket. The agent has permission to run Podman.
For this example, a local image contains `glxy` on PATH and a checkout
with its offline dependencies at `/work`. These are example prerequisites,
not an image supplied by Galaxy.

The agent runs this script through **`shell(executor="e1", …)`**. A
[Podman bind mount](https://docs.podman.io/en/latest/markdown/podman-run.1.html)
exposes just a fresh directory for the executor listener. The guest has
no access to the Galaxy session control socket.

```sh
set -eu
dir=$(mktemp -d "${XDG_RUNTIME_DIR:?}/glxy.XXXXXXXX")
cid=$(podman run --detach --rm --pull=never --network=none --user=0 \
    --volume "$dir:/run/attach:Z" --entrypoint glxy localhost/rust-test \
    executor --listen unix:///run/attach/exec.sock)
printf 'container=%s uri=unix://%s/exec.sock\n' "$cid" "$dir"
```

The agent keeps the returned container ID for cleanup. Detached startup
can finish before the listener is ready. Wait for the socket on `e1` with
a bounded timeout, then let Galaxy verify the handshake. Illustrative calls
using the returned values follow.

```text
connect_executor(via="e1", name="linux", uri="unix:///run/user/1000/glxy.Ab12Cd34/exec.sock", root="/work")
  executor="e2"  via="e1"  state="ready"

shell(executor="e2", command="cargo test --offline", yield_ms=1000)
  process="p7"
read(executor="e1", path="Cargo.toml")
process_read(process="p7", cursor=0, wait_ms=5000)
  executor="e2"  exited  exit_code=0

disconnect_executor(executor="e2")
shell(executor="e1", command="podman stop <returned-container-id>")
```

Use the original host shell for cleanup even if attachment fails. After
the container exits, remove any leftover socket and the temporary directory.
A fresh image checkout does not contain uncommitted changes from `e1`.

## Required routing through `via`

Every `connect_executor` call names the host that opens the socket. Use
`via="server"` for the session server itself, including the first connection
from an empty session. Reserve `server` outside the executor ID space.
Use a live executor ID for any other host. Missing, stale, unauthorized or
unsupported routes fail before dialing. Never try the same path on another
host. The `uri` belongs to the dialer and `root` belongs to the new child.

```text
session server
  └── e1  remote workstation                via="server"
       └── e2  Podman container             via="e1"
            └── e3  guest behind a relay    via="e2"
```

If a guest relay is listening inside the container, attach another level.

```text
connect_executor(via="e2", name="guest", uri="unix:///run/guest.sock", root="/src")
  executor="e3"  via="e2"  state="ready"
read(executor="e3", path="Cargo.toml")
```

Subsequent calls address the child directly by ID. The session server
retains the route. Neither the model nor the TUI repeats the chain.

For QEMU or a libkrun-based launcher, the agent arranges guest startup
and a stream relay using the facilities available on that host. For
example, forward a host Unix socket over a persistent connection to the
guest's executor listener. Sharing a directory across a VM boundary alone
does not establish a stream between kernels. The same Galaxy call works
once the relay is listening.

### Transport and lifetime

1. Authorize the exact route and pin the parent's live connection. For
   `server`, open the Unix stream locally. Otherwise require relay support
   on the selected parent and request a Unix stream on that connection.
   The parent enforces its local socket policy before opening the path.
2. Add open, bidirectional data and close operations to the executor
   protocol. Multiplex streams by connection-scoped ID with ordered,
   bounded chunks and per-stream flow control. Keep unrelated RPCs moving
   when a child stalls. Propagate EOF, cancellation and errors in both
   directions. A relay has access to child traffic, so include the route
   in trust decisions.
3. Feed either stream into [JsonRpcConnection::from_stream](../backend/crates/executor-protocol/src/connection.rs).
   The session server runs the ordinary executor handshake end to end.
   Recheck the parent before registering the new child. Close the stream
   if initialization fails or the parent was revoked during attachment.
4. Save an immutable parent ID with each new attachment. A fresh ID can
   have only an existing parent. Bound route depth and open stream count.
   Disconnecting `e2` revokes `e2` and `e3` together, leaving `e1` and its
   other children usable. Show affected descendants before approval.
   Parent loss also invalidates pending approvals, processes and editor
   references throughout the subtree. Report unknown remote outcomes.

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
| [Interactive editor](editor-files.md) | `close_editor` and `process_read` while needed | Same |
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
in executor-less sessions. Permission to attach a socket is separate
from permission to run commands. A subagent can receive a subset of
executor IDs without permission to attach new ones.

- Expose inventory and permitted connection tools even with **zero connected
  executors**. In that case the model can attach a user-provided socket.
  It needs an existing shell to launch Podman. Show disconnect when there
  is a target the agent can detach.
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
| `list_executors()` | Return session-visible IDs, names, `via`, roots, operations, relay and detach permissions. An empty list is valid. |
| `connect_executor(via, name, uri, root)` | Connect to an authorized Unix socket, initialize the executor and validate the absolute root in its filesystem. Return a ready session-local ID and its route. Reject duplicate names. |
| `disconnect_executor(executor)` | Revoke the attachment and its descendants. Return affected IDs. Only allow agent-managed attachments by default. Report any interrupted processes. |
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

- Treat a socket path as a request to use the selected dialer's local privileges.
  Accept absolute Unix socket URIs only. Before dialing, require user
  approval through ACP for the exact route, endpoint, label and root unless
  backend policy already permits the endpoint. Display where the socket
  will be opened. Restrict unattended access to private directories
  approved for executor sockets. Reject path traversal and symlink
  escapes. Never grant blanket access to host sockets. A successful
  protocol handshake alone does not establish trust.
- Use the existing [Unix client](../backend/crates/glxy-acp/src/tool_router/config.rs)
  with bounded connect and initialize timeouts. Verify the root through
  executor filesystem RPC. The root sets the working directory. The environment
  enforces the security boundary. Route files directly to that executor without ACP mounts.
  Reject a failed handshake or invalid root without publishing a target.
- Keep agent attachments private to the calling session. Check names again
  at insertion to handle concurrent connects. On transport loss, remove
  the target from routing and refresh inventory. Never silently reopen a
  path that may now point to a different machine.
- On session close, close owned connections. Disconnecting does not stop
  a detached container or VM. The agent should arrange runtime-level expiry
  where available and report resources left running after failed cleanup.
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
   client. Make `/executors` report that same view through ACP.
   Scope skill instructions to their target.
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
3. **Prove direct and relayed attachment together.** Start a real executor outside
   Galaxy's session server. Attach from an empty session, run two commands
   and read a file across model steps. Disconnect and reconnect to the same
   listener. Implement the relay and repeat through a remote parent
   with the Podman bind mount and a forwarded VM socket. Reuse the [process RPCs](../backend/crates/executor-protocol/src/protocol.rs)
   for the terminal profile once cancellation, output retention and cleanup
   are covered.
4. **Evaluate profile choices.** Run the same tasks per model with each
   supported profile. Record completion, malformed calls, edit retries,
   tool tokens and latency. Treat wrong-target execution, permission bypass
   and cross-session access as release blockers regardless of completion rate.

### Acceptance cases

- Connect from zero, use tools on the very next inference in the same reply,
  then remove the last target. Inventory remains available for another connection.
- Put different listeners at the same path on the server and parent.
  Verify explicit routing and reject omitted or denied routes without a
  dial. Attach a grandchild, lose its parent mid-handshake and verify
  no orphan is registered. Repeat after attachment with a pending editor
  and confirm a sibling remains responsive.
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
