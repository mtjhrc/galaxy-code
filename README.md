# Galaxy Code (`glxy`)

> **Project status:** Galaxy Code is a work in progress and is not ready for
> production use.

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

[Start a session and connect the TUI](docs/getting-started.md). Use `glxy` for chat,
`glxy --here` for local work or `glxy --ssh HOST` for remote work.

## Architecture

```text
TUI  ◄──── ACP over Unix socket ────►  Session server
                                           │
                                   JSON-RPC over sockets or stdio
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
The server manages local and SSH executors independently of the TUI.
Quit and use `/resume` from another client to continue with the same resources.

Attach an executor to the current session with `/connect NAME URI`.
Use `/executors` to see live IDs and `/permissions` to adjust approvals.
See [configuration](docs/config.md) for filesystem routing rules.

## Development

- [Build and test](docs/install.md)
- [Rust workspace and crate map](glxy/README.md)
- [Session commands](docs/slash_commands.md) and [scripted prompts](docs/exec.md)
- [Project instructions](docs/agents_md.md) and [command approval](glxy/docs/command_execution_approval_flow.md)
