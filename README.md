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
| `glxy session --socket PATH` | Run the model loop, persist conversations in SQLite and route tools |
| `glxy executor --listen unix:///path/to/socket` | Run commands, access files, analyze code and discover agents and skills |

**The session server is a pure router for project tools.** Keep shell and
project filesystem operations out of the server. An executor runs commands
on its own machine. Use `/ssh user@host` for a remote machine.
Use `/connect --local NAME URI` when the TUI can reach an executor socket.
Both use the existing ACP connection to carry executor traffic.

Attach an executor to the current session with `/connect NAME URI`.
Use `/executors` to see live IDs and `/permissions` to adjust approvals.
See [configuration](docs/config.md) for filesystem routing rules.

## Implementation status

- **Session lifecycle** — The TUI creates, lists and loads sessions over ACP.
  The server replays history and streams messages, command output and tool
  updates, including recorded duration in `_meta.durationMs`.
- **Executor routing** — New sessions start without executors. The TUI and
  model share the session's live connections. Use `/ssh user@host` to deploy and
  attach a remote executor. User attachments start in Ask. For model
  attachments you choose the policy when approving the connection.
- **Open work** — Wire up session forking.
  The current TUI fork action starts a fresh session without copying history.

See the [ACP integration status](glxy/docs/acp-migration.md) and
[TUI work remaining](ACP_DELEGATION_TODO.md) for implementation details.

## Development

- [Build and test](docs/install.md)
- [Rust workspace and crate map](glxy/README.md)
- [Session commands](docs/slash_commands.md) and [scripted prompts](docs/exec.md)
- [Project instructions](docs/agents_md.md) and [command approval](glxy/docs/command_execution_approval_flow.md)
