# Galaxy Code (`glxy`)

A terminal-based AI coding agent built in Rust with a 3-process architecture.

> **WIP** — The multi-process executor architecture is actively being built out.
> Tool execution (shell, read, write, edit) requires a connected `glxy executor`
> process and is not yet wired end-to-end. See [Architecture](#architecture) and
> [Implementation Status](#implementation-status) below.

## Architecture

Three cooperating processes, all compiled into a single `glxy` binary,
communicating over Unix domain sockets:

```
 ┌─────────────────────────────────────────────────────────────┐
 │                       glxy binary                          │
 │                                                            │
 │  ┌─────────────┐   UDS / ACP   ┌──────────────────┐       │
 │  │ TUI         │◄─────────────►│ Session Server   │       │
 │  │ Frontend    │               │                  │       │
 │  │ (ratatui)   │               │ LLM · sessions   │       │
 │  └─────────────┘               │ tool routing     │       │
 │                                └────────┬─────────┘       │
 │                                         │ UDS / JSON-RPC  │
 │                                  ┌──────┴──────┐          │
 │                                  │  Executor   │          │
 │                                  │             │          │
 │                                  └─────────────┘          │
 └─────────────────────────────────────────────────────────────┘
```

| Subcommand | Process | Role |
|---|---|---|
| `glxy` | TUI Frontend | Renders chat UI, forwards input to Session Server via ACP |
| `glxy session` | Session Server | Drives LLM turn loop, manages sessions (SQLite), routes tool calls |
| `glxy executor` | Executor | Executes shell commands and filesystem ops on the machine it runs on |

### Key design rules

- The **Executor executes commands on the machine it runs on** — it never proxies to another machine. To run commands on a remote host, run a `glxy executor` there and forward its socket to the Session Server (e.g. via SSH tunnel). The Session Server can connect to multiple Executors on different machines simultaneously.
- The **Session Server never executes commands itself** — it is a pure router. All tool execution goes through a connected Executor.
- The **TUI never reads backend config** and the **backend never reads TUI config** — config is communicated over ACP if needed.
- **No hardcoded model names** outside of tests.
- **No compatibility shims** between internal components — we fork everything and fix the API directly.

### Protocols

- **TUI ↔ Session Server**: ACP (agent-client protocol) over Unix domain socket
- **Session Server ↔ Executor**: JSON-RPC over Unix domain socket

### Multi-executor

A single Session Server can connect to multiple Executors simultaneously.
Each Executor runs locally on its own machine. The Session Server routes
tool calls by executor name:

```
Session Server ──┬──► Executor (local)
                 ├──► Executor (container, via forwarded socket)
                 └──► Executor (remote VM, via SSH tunnel + socat)
```

## Implementation Status

### Done

- [x] TUI talks ACP over UDS to Session Server
- [x] Session Server orchestrates LLM + tool calls
- [x] Command output streaming (pipe-based, real-time chunks)
- [x] Tool call duration persisted in DB, sent via `_meta.durationMs`
- [x] Session restore with history replay
- [x] UDS transport on Executor
- [x] Single `glxy` binary with `session` / `executor` subcommands
- [x] Executor crate split: `executor-protocol`, `executor` (server), `executor-client`
- [x] **Sub-task 1**: All in-process tool execution removed from Session Server (`executor_tools.rs`, `fs.rs`, `DeveloperClient` dispatch deleted)
- [x] **Sub-task 2**: `ToolBackend` trait + `RpcToolBackend` (Executor JSON-RPC) + `AcpFsBackend` (ACP frontend delegation)
- [x] **Sub-task 3**: `ExecutorRegistry` — hot-plug add/remove, insertion-ordered, default executor
- [x] **Sub-task 4**: `FsRouter` — longest-prefix mount matching, ACP-with-executor-fallback routing
- [x] **Sub-task 5**: `ToolRouter` implementing `McpClientTrait` — dispatches shell/read/write/edit to the correct Executor via the registry
- [x] **Sub-task 7 (partial)**: `ToolRouter` wired into `GooseAcpAgent` as the `developer` extension

### In Progress / Next

- [ ] **Sub-task 6**: `ExecutorsConfig` TOML + URI dispatch — load executor connections from config file at startup
- [ ] **Sub-task 7 (remainder)**: Full wiring — `AcpFsBackend` per session from ACP handshake, system prompt extension, clean up remaining dead code (`builtins` field, etc.)
- [ ] **Sub-task 8**: Entrypoint flag + `run.sh` config generation — auto-launch all 3 processes
- [ ] **Sub-task 9**: `/connect`, `/disconnect`, `/executors` slash commands — hot-plug executors from TUI

### Future

- [ ] PTY support in Executor
- [ ] Remove AcpTools / TUI file delegation entirely once FsRouter is the default
- [ ] Feature-gated single-component binaries (`--no-default-features --features executor-only`)
- [ ] Multi-executor routing exposed in TUI

## Workspace

- [`glxy/`](./glxy) — main Cargo workspace: TUI, Session Server, Executor, and supporting crates
- [`docs/`](./docs) — product and implementation docs carried over from the fork

## Quickstart

Build from source:

```shell
cd glxy
cargo build -p galaxy-code-cli
```

Run:

```shell
./target/debug/glxy --help
```

## Docs

- [Installing & building](./docs/install.md)
- [Configuration](./docs/config.md)
- [Getting started](./docs/getting-started.md)
