# GLXY Architecture Goal

Target architecture for the glxy coding agent. This document describes the
end-state we are moving toward and tracks what needs to change to get there.

---

## Architecture Overview

Three cooperating processes, all shipped inside a **single `glxy` binary**,
communicating over **Unix domain sockets**.

```
 ┌───────────────────────────────────────────────────────────────────────┐
 │                          glxy binary                                 │
 │                                                                      │
 │  ┌──────────────┐     UDS / ACP      ┌────────────────┐             │
 │  │              │◄──────────────────►│                │             │
 │  │   TUI        │                    │  Session       │             │
 │  │   Frontend   │                    │  Server        │             │
 │  │              │                    │                │             │
 │  └──────────────┘                    │  (LLM, DB,    │             │
 │                                      │   sessions)   │             │
 │                                      │                │             │
 │                                      └──────┬─────────┘             │
 │                                             │                       │
 │                                     UDS / JSON-RPC                  │
 │                                             │                       │
 │                                      ┌──────┴─────────┐             │
 │                                      │                │             │
 │                                      │  Agent         │             │
 │                                      │  Server(s)     │             │
 │                                      │                │             │
 │                                      └────────────────┘             │
 └───────────────────────────────────────────────────────────────────────┘
```

### Transport

- Primary transport: **Unix domain sockets** for all IPC.
- Alternative transports (TCP, WebSocket, etc.) may be added later behind
  trait abstractions but are not required for the initial implementation.

---

## Components

### 1. TUI Frontend

The terminal user interface. A ratatui-based TUI app.

**Responsibilities:**
- Render the chat UI, approval modals, model/config pickers.
- Accept user input (prompts, approvals, slash commands).
- Forward everything to the Session Server over ACP.
- Display streamed responses, tool call status, diffs, etc.

**Does NOT:**
- Execute any agent tools or shell commands.
- Read or write user project files.
- Talk to LLMs directly.
- Access the session database.

**Connects to:** Session Server over Unix domain socket using the ACP protocol.

### 2. Session Server

The brain. Manages sessions, talks to LLMs, orchestrates agent turns.

**Responsibilities:**
- Persist sessions and threads (SQLite).
- Talk to LLM providers (OpenAI, Anthropic, Google, etc.).
- Drive the agent turn loop: send prompts, receive tool calls, dispatch
  tool executions to Agent Servers, collect results, feed back to LLM.
- Route approval requests to the TUI Frontend via ACP.
- Manage configuration (models, providers, policies).
- Connect to one or more Agent Servers to dispatch tool calls.

**Does NOT:**
- Execute any agent tools or shell commands itself.
- Directly read or write user project files.
- Render any UI.

**Connects to:**
- TUI Frontend over Unix domain socket (ACP protocol, server side).
- Agent Server(s) over Unix domain socket (JSON-RPC).
- LLM providers over the internet (HTTPS).

### 3. Agent Server (Executor)

The hands. Executes commands and accesses the filesystem on behalf of the
agent.

**Responsibilities:**
- Execute shell commands (PTY or pipe-based).
- Perform filesystem operations (read, write, copy, remove, list, stat).
- Stream command output back to the Session Server.
- Report process lifecycle (started, output, exited, closed).

**Does NOT:**
- Talk to LLMs.
- Manage sessions or threads.
- Render any UI.
- Make approval decisions (the Session Server decides what to execute; the
  Agent Server executes it).

**Connects to:** Session Server over Unix domain socket (JSON-RPC).

---

## Protocols

### TUI <-> Session Server: ACP (over Unix domain socket)

The existing ACP protocol (via `sacp`) is the interface between frontend and
session server. We extend it with custom methods as needed. Key operation
categories:

| Category | Examples |
|---|---|
| Thread lifecycle | `thread/start`, `thread/resume`, `thread/list`, `thread/fork`, `thread/read` |
| Turn lifecycle | `turn/start`, `turn/steer`, `turn/interrupt` |
| Approvals | `requestPermission` (server-initiated) |
| Config | `config/read`, `config/write`, `model/list` |
| Streaming | `SessionNotification` (turn updates, tool calls, output) |

### Session Server <-> Agent Server: JSON-RPC (over Unix domain socket)

Based on the existing `exec-server` protocol, adapted to use Unix domain
sockets instead of WebSocket. Key operation categories:

| Category | Methods |
|---|---|
| Handshake | `initialize`, `initialized` |
| Process control | `process/start`, `process/read`, `process/write`, `process/terminate` |
| Process events | `process/output`, `process/exited`, `process/closed` (server-push) |
| Filesystem | `fs/readFile`, `fs/writeFile`, `fs/createDirectory`, `fs/getMetadata`, `fs/readDirectory`, `fs/remove`, `fs/copy` |

---

## Multi-Machine / Multi-Agent-Server

A single Session Server can connect to **multiple Agent Servers**
simultaneously. Each Agent Server may run:

- On the same machine (default: launched automatically by the `glxy` binary).
- In a container or VM on the same machine (user sets up socket passthrough).
- On a completely different computer (user sets up socket forwarding, e.g.
  via `socat`, SSH tunnel, or network-aware socket proxy).

This enables a single coding session to operate across multiple machines,
environments, or sandboxed contexts.

```
                         ┌──────────────────┐
                         │  Session Server  │
                         └──────┬───────────┘
                                │
                ┌───────────────┼───────────────┐
                │               │               │
         ┌──────┴──────┐ ┌─────┴───────┐ ┌─────┴───────┐
         │ Agent Server│ │ Agent Server│ │ Agent Server│
         │ (local)     │ │ (container) │ │ (remote VM) │
         └─────────────┘ └─────────────┘ └─────────────┘
```

---

## Sandboxing

For the **initial PoC**, the `glxy` binary does **not** provide built-in
sandboxing for Agent Servers. The Agent Server process runs with the same
privileges as the user who launched it.

It is the **user's responsibility** to sandbox Agent Servers if desired, by:

- Running the Agent Server inside a container (Docker, Podman, etc.).
- Running inside a VM (Firecracker, QEMU, etc.).
- Using OS-level sandboxing (bubblewrap, Flatpak, etc.).
- Setting up Unix domain socket passthrough between the sandbox and the
  host where the Session Server runs.

Future iterations may add built-in sandboxing support (e.g., automatic
container launch, bubblewrap wrapping, landlock policies), but that is
explicitly out of scope for the initial implementation.

---

## Current State vs. Target

### What already exists and can be reused

| Component | Current state | Target state |
|---|---|---|
| **TUI Frontend** (`galaxy-code-tui`) | Connects to backend over UDS/ACP. Does not execute tools. | Largely ready. Already talks ACP over Unix socket. |
| **ACP Protocol** (`galaxy-code-acp-protocol`, `sacp`) | Defines typed messages for thread/turn/config/approval. | Extend as needed. Core protocol is stable. |
| **ACP Client** (`galaxy-code-acp-client`) | Wraps `GooseAcpClient`, connects over UDS. | Reuse as-is. |
| **ACP Server** (`goose-acp`) | Serves ACP, drives agent loop, executes tools directly. | Must stop executing tools directly; delegate to Agent Server(s). |
| **Agent core** (`goose`) | Agent loop, providers, session/thread management. | Split: session/LLM logic stays in Session Server; tool dispatch goes to Agent Server. |
| **Exec Server** (`galaxy-code-exec-server`) | Standalone process control + FS server over WebSocket/JSON-RPC. | Adapt transport from WebSocket to UDS. Wire into agent tool dispatch. |
| **Session storage** (`goose` session_manager, thread_manager) | SQLite-based session/thread persistence. | Keep in Session Server. |
| **LLM Providers** (`goose/src/providers/`) | 50+ provider implementations. | Keep in Session Server. |
| **Entrypoint** (`galaxy-code-cli` / `glxy`) | Launches TUI or backend subcommand. | Extend to launch all 3 processes and wire their sockets. |

### What needs to change

#### 1. Extract tool execution from the Session Server

**Current:** `goose` agent loop calls `extension_manager.dispatch_tool_call()`
which executes shell commands via `developer/shell.rs` directly in the backend
process.

**Target:** Tool calls that involve command execution or filesystem access must
be forwarded to an Agent Server over JSON-RPC instead of being executed
in-process. The Session Server becomes a pure orchestrator.

Key files to change:
- `goose/src/agents/agent.rs` — tool dispatch logic
- `goose/src/agents/platform_extensions/developer/shell.rs` — direct shell spawning
- `goose/src/agents/platform_extensions/developer/` — all developer extension tools
- `goose-acp/src/server.rs` — the ACP server that currently owns the agent

#### 2. Adapt exec-server transport to Unix domain sockets

**Current:** `exec-server` uses WebSocket over TCP (`tokio-tungstenite`).

**Target:** Use Unix domain sockets as the primary transport. The JSON-RPC
message framing can remain the same; only the underlying stream changes from
`TcpStream` + WebSocket to `UnixStream` + length-prefixed or newline-delimited
JSON.

Key files to change:
- `exec-server/src/server/transport.rs` — add UDS listener
- `exec-server/src/client.rs` — add UDS connect
- `exec-server/src/connection.rs` — abstract over stream type

#### 3. Wire Agent Server into the Session Server's tool dispatch

**Current:** The `ExecServerClient` exists but is not connected to the agent
loop. The `Environment` / `EnvironmentManager` abstraction dispatches locally
vs. remotely but is not used by the goose agent.

**Target:** The Session Server's agent loop uses `ExecServerClient` (or a
similar trait) to dispatch tool calls to connected Agent Server(s).

New work:
- Create a tool dispatch adapter that translates `dispatch_tool_call` into
  `ExecServerClient` RPC calls.
- Handle multi-agent-server routing (which Agent Server should handle a
  given tool call).
- Plumb Agent Server connection lifecycle into the Session Server startup.

#### 4. Orchestrate all three processes from the entrypoint

**Current:** `glxy` launches TUI, which expects `--glxy-socket` pointing to
an already-running backend. The backend is started separately via
`glxy backend --socket <path>`.

**Target:** `glxy` (with no subcommand) should:
1. Create temporary Unix domain socket paths.
2. Fork/spawn the Session Server process.
3. Fork/spawn the default Agent Server process.
4. Launch the TUI Frontend, connected to the Session Server.
5. On exit, clean up child processes and socket files.

Key files to change:
- `entrypoint/glxy/src/main.rs` — process orchestration

#### 5. Remove direct file I/O delegation to TUI (AcpTools/fs.rs)

**Current:** When the TUI declares `fs_read`/`fs_write` capabilities, the
backend delegates file reads/writes back to the TUI over ACP (`AcpTools`,
`goose-acp/src/fs.rs`). This is a workaround for the backend not having
direct file access in some configurations.

**Target:** File I/O is the Agent Server's job. The Session Server should never
ask the TUI to read/write files. Remove the `AcpTools` delegation path.

Key files to change:
- `goose-acp/src/fs.rs` — remove or repurpose
- `goose-acp/src/server.rs` — remove AcpTools wiring

---

## Implementation Phases

### Phase 1: Agent Server over UDS (PoC)

1. Add Unix domain socket transport to `exec-server` (alongside existing
   WebSocket for backwards compat during transition).
2. Create a tool dispatch adapter in the Session Server that routes
   shell/filesystem tool calls to an Agent Server via `ExecServerClient`.
3. Update the `glxy` entrypoint to spawn all 3 processes automatically.
4. Verify the full loop: user prompt -> TUI -> Session Server -> LLM ->
   tool call -> Agent Server -> result -> LLM -> response -> TUI.

### Phase 2: Clean separation

5. Remove direct tool execution from the Session Server (delete
   `developer/shell.rs` direct spawn paths).
6. Remove `AcpTools`/fs.rs TUI file delegation.
7. Ensure all tool calls route through Agent Server(s).

### Phase 3: Multi-Agent-Server

8. Support connecting multiple Agent Servers to one Session Server.
9. Add Agent Server routing/selection logic.
10. Document socket passthrough setup for containers/VMs/remote machines.

### Phase 4: Polish

11. Graceful shutdown and reconnection handling.
12. Agent Server health monitoring and status reporting.
13. Consider built-in sandboxing options (optional, user-facing).

---

## Legacy Protocol Elimination (`galaxy_code_protocol`)

The `galaxy_code_protocol` crate defines the old Codex-era internal protocol
(`Op`/`EventMsg` submission/event queue). It is **not** the ACP wire protocol.

Currently the `acp-client` crate translates between ACP wire messages and
`galaxy_code_protocol` types, and the TUI consumes those translated types.
This double-translation layer must be eliminated:

1. **Short term:** Stop adding new uses of `galaxy_code_protocol` types in
   the TUI. All new TUI code should use ACP-native types from
   `galaxy_code_acp_protocol` directly.
2. **Medium term:** Replace existing `galaxy_code_protocol` usage in the TUI
   with ACP-native types. Remove the translation layer in `acp-client`.
3. **Long term:** Delete `galaxy_code_protocol` entirely. The backend may
   keep its own internal types but they should not leak to the TUI.

The only protocol between TUI and Session Server is ACP. Period.

---

## Non-Goals (for now)

- Built-in sandboxing (user responsibility in PoC).
- Alternative transports beyond UDS (TCP, WebSocket can come later).
- GUI frontends (TUI only for now).
- Agent Server discovery/registration protocols (manual socket paths).
- Distributed session storage (SQLite on the Session Server is fine).
