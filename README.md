# Galaxy Code (`glxy`)

Galaxy Code is a terminal coding agent written in Rust. One binary runs the
chat interface, the session server, and one or more executors as separate
processes. You can chat without an executor. To run shell commands or change
project files, connect an executor where the work should happen.

## Quickstart

From the repository root, build the binary and configure a provider.

```sh
cd glxy
cargo build --locked -p galaxy-code-cli
./target/debug/glxy setup
```

[Start a session and connect the TUI](docs/getting-started.md). The TUI
requires `--glxy-socket`. The guide covers both chat and a local executor.

## Architecture

```text
TUI  ◄──── ACP over Unix socket ────►  Session server
                                           │
                                   JSON-RPC over Unix sockets
                                           ├──► Executor on this machine
                                           └──► Executor in a container or remote host
```

| Command | Responsibility |
| --- | --- |
| `glxy --glxy-socket PATH` | Render chat, collect approvals, send prompts and display streamed updates |
| `glxy session --socket PATH [--executors-config FILE]` | Run the model loop, persist conversations in SQLite and route tools |
| `glxy executor --listen unix:///path/to/socket` | Run commands, access files, analyze code and discover agents and skills |

**The session server is a pure router for project tools.** Keep shell and
project filesystem operations out of the server. An executor runs commands
on its own machine. To target a remote machine, run the executor there and
forward its Unix socket to the session server.

The first registered executor is the default. Tool calls can name a different
executor with the `executor` argument. See [configuration](docs/config.md) for
the connection format and filesystem routing rules.

## Implementation status

- **Session lifecycle** — The TUI creates, lists and loads sessions over ACP.
  The server replays history and streams messages, command output and tool
  updates, including recorded duration in `_meta.durationMs`.
- **Executor routing** — The session server loads named executors from TOML
  and registers `executor-tools` with the agent. The executor handles shell
  and file operations, code analysis, and agent and skill discovery.
- **Runtime connections** — `/connect`, `/disconnect` and `/executors` operate
  on the server registry. **Existing sessions retain their own copy.**
  Disconnecting an executor from that registry does not revoke access in
  a running session. Start a new session to pick up the changed registry.
- **Open work** — Keep routing in sync with connection changes, align the
  tool list with the executor operations, and wire up session forking.
  The current TUI fork action starts a fresh session without copying history.

See the [ACP integration status](glxy/docs/acp-migration.md) and
[TUI work remaining](ACP_DELEGATION_TODO.md) for implementation details.

## Development

- [Build and test](docs/install.md)
- [Rust workspace and crate map](glxy/README.md)
- [Session commands](docs/slash_commands.md) and [scripted prompts](docs/exec.md)
- [Project instructions](docs/agents_md.md) and [command approval](glxy/docs/command_execution_approval_flow.md)
