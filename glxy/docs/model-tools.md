# Model tools and on-demand executors

Design proposal. The examples describe a future API. Today Galaxy connects
to [already running executors](../../docs/config.md#executors).

Give the model one set of coding tools and an explicit choice of machine.
Let it rent a session-scoped executor from a backend-defined template, then
use the same tools there as on a developer's workstation. A second executor
adds a target to the inventory. It costs zero additional coding tool schemas.

## What the model sees

Suppose the user asks to test their uncommitted changes on Linux while
leaving the workstation available. These examples use logical tool names,
omitting extension prefixes. IDs and limits are illustrative.

```text
list_executors()
  ready   e1  workstation  /project  read, edit, shell, snapshot
  template    linux-test   /work     isolated copy, no egress, 20 min max

spawn_executor(template="linux-test", source="e1", purpose="Test current changes")
  e2  starting  expires_at=2026-12-27T12:20:00Z

list_executors(wait_for="e2", wait_secs=10)
  e2  ready  /work  read, edit, shell  snapshot=s17

shell(executor="e2", command="cargo test --offline", yield_ms=1000)
  e2  running  process=p7
read(executor="e1", path="Cargo.toml")
process_read(process="p7", cursor=0, wait_ms=5000)
  e2  exited  exit_code=0  next_cursor=824  ...output...
release_executor(executor="e2")
  e2  released
```

The test result applies to snapshot `s17`. Later workstation edits require
another snapshot. The VM retains files and running processes across calls.
Each fresh shell starts independently. Use a process handle for a persistent
shell. There is no global switch of active machine.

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
| Manage machines | `list_executors`, `spawn_executor`, `release_executor` when applicable | Same |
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
in executor-less sessions. Gate agent delegation separately from machine
creation. `list_agents` discovers definitions. It does not start a worker.
A subagent can receive a narrower set of executor IDs and shares its
parent's resource budget. It gets no implicit provisioning rights.

- Show inventory when there is a visible target or an eligible template.
  Show spawn even with **zero connected executors** if a launch is allowed.
  Show release for owned live leases, including pending launches.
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
| `list_executors(wait_for?, wait_secs?)` | Return visible IDs, labels, state, roots, operations, ownership, expiry and eligible template constraints. Optional bounded wait for one transition. Never return credentials or transport addresses. |
| `spawn_executor(template, purpose, source?)` | Request one lease. Template determines whether a source is required or forbidden. Return a unique ID and actual state as soon as the request is accepted. |
| `release_executor(executor)` | Cancel provisioning or destroy the session's leased resource. Repeat calls return current cleanup state. Reject attempts to destroy a user-connected target. |
| `shell(executor, command, workdir?, timeout_secs?, yield_ms?, tty?)` | Yield returns a process handle while execution continues. A hard timeout terminates the process. Report exit, truncation and termination separately. |
| `process_read(process, cursor, wait_ms?)` | Return bounded output, next cursor and state. Report lost output explicitly. |
| `process_write(process, input)`, `process_stop(process)` | Send input to an interactive process or terminate it. Bind handles to session, executor incarnation and process. |

A display name can be reused. An executor ID cannot. Replacing a connection
revokes its old ID, working directory, pending approvals and process handles.
A stale call fails with `executor_gone` and an invitation to refresh inventory.
Never retry on another machine. Reject an unsupported operation before any
I/O. If a connection drops after submission, report an unknown outcome
unless the backend can establish what happened.

## How a VM starts

The session server owns a configured provisioner independent of connected
executors. The first implementation should use one operator-managed VM
launcher. A configured template pins the image with `glxy executor` installed,
workspace policy, CPU, memory, network access, maximum lifetime, concurrency
and any cost limit. The model supplies no arbitrary launcher command, URI,
credentials, mount list or image. Keep the launcher and its credentials
outside model-accessible environments.

1. Resolve the template and source under session policy. Show the user the
   purpose, source, data destination, network, lifetime and cost bounds via
   ACP when approval is required. Allow preauthorized templates within
   explicit limits. Recheck grants and reserve quota atomically.
2. Persist a lease and a server-generated operation ID before provisioning.
   Deduplicate redelivery by session and tool call ID. Use the same operation
   ID with the launcher for retries and reconciliation. Distinct tool calls
   can intentionally request identical VMs.
3. Boot the guest. The launcher establishes one authenticated tunnel to its
   executor socket and returns a private local Unix socket to the server.
   Reuse the executor JSON-RPC connection for every operation. No model SSH
   commands or public executor listener are needed.
4. Verify guest identity, complete initialization, verify the workspace
   root and obtain supported operations. Extend executor initialization to
   report these facts. Publish the target as ready only after setup succeeds.
5. On release, expiry or session close, revoke access first, stop processes,
   destroy the guest and confirm cleanup. Keep failed cleanup visible and
   charged against quota until reconciled. Use launcher-enforced expiry and
   reconcile persisted leases after server restart. A lost TUI connection
   alone need not end a resumable session.

A cancelled launch follows the same cleanup path even if the VM appears
late. A failed launch reports the failing step and cleanup state. Never
infer successful destruction from a closed socket.

### Workspace transfer is a separate permission

Start with empty workspaces and optional one-way copies from a source
executor. A copy requires explicit export permission on the source and an
approved destination. Capture a bounded manifest of allowed workspace files
including eligible uncommitted changes. Exclude credentials, Git metadata,
ignored files and escaping symlinks. Fail on inconsistent capture or an
unavailable source. Report exclusions and a snapshot ID. A template with
no network needs dependencies baked in for offline tests.

The guest owns its copy. Route guest file operations directly to the guest.
ACP path mappings do not copy files. Keep automatic write-back out of v1.
For a fix found in the VM, read the diff there, then submit an explicit
edit against the original executor with fresh context and normal approval.
Release discards guest-only changes. Warn before discarding user work.

## Implementation sequence

1. **Fix routing and visibility first.** [Session setup](../backend/crates/glxy-acp/src/server.rs)
   currently copies global handles and builds session-specific filesystem
   routes. Keep a live view of user connections plus a private lease table
   per session. Build ACP filesystem routes per client. Make `/executors`
   report that same view through ACP. Keep user connection management
   separate from lease destruction. Scope skill instructions to their target.
   Fix the [schema gaps](../../ACP_DELEGATION_TODO.md#executor-access),
   including the unlisted `read` handler. Key working directories by ID and
   initialize guest paths from the guest root.
2. **Select and refresh tools.** Split lifecycle dispatch from the
   [router's](../backend/crates/glxy-acp/src/tool_router/mod.rs) initial
   handle lookup. Its empty-registry branch currently returns no tools.
   On registry, profile, policy or capability changes, advance a revision.
   Invalidate the [extension cache](../backend/crates/glxy/src/agents/extension_manager.rs)
   when definitions change. Check the revision before each provider request
   in the [reply loop](../backend/crates/glxy/src/agents/agent.rs) and rebuild
   [tools and prompt](../backend/crates/glxy/src/agents/reply_parts.rs)
   together when needed. Refresh inventory separately for state-only changes.
   Validate dispatch against both the offered set and current authorization.
3. **Prove the VM path with compact tools.** Launch an empty VM from a
   session with no executors. Run two commands and read a file across model
   steps on the same VM. Release it and verify destruction. Add source
   snapshots next. Reuse the [process RPCs](../backend/crates/executor-protocol/src/protocol.rs)
   for the terminal profile once cancellation, output retention and cleanup
   are covered.
4. **Evaluate profile choices.** Run the same tasks per model with each
   supported profile. Record completion, malformed calls, edit retries,
   tool tokens and latency. Treat wrong-target execution, permission bypass
   and leaked VMs as release blockers regardless of completion rate.

### Acceptance cases

- Spawn from zero, use tools on the very next inference in the same reply,
  then remove the last target. Inventory remains available for another launch.
- Run commands on two machines with identical paths and different contents.
  Disconnect one during approval and reuse its label. No old call reaches
  the replacement. No guest read reaches the client filesystem.
- Switch profiles while a process is running. Keep server-side cancellation
  and cleanup available even when the new model cannot interact with it.
  A denied file remains denied through both patch and replacement tools.
- Race two launches for one remaining slot, replay a tool call, cancel during
  boot, lose the tunnel and restart the server during destruction. Verify
  actual launcher resources and quota after reconciliation.
- Deny export, try another session's lease ID and try releasing a user-owned
  executor. Verify no data transfer, command or destruction occurred.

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
