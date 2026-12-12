# Galaxy Code Rust workspace

Build the `glxy` binary from this directory with
`cargo build --locked -p galaxy-code-cli`. The binary's package is
`galaxy-code-cli`. The `glxy` package is the backend library.

See [getting started](../docs/getting-started.md) to start the processes and
[configuration](../docs/config.md) for provider, terminal and executor settings.

## Crate map

| Path | Responsibility |
| --- | --- |
| [entrypoint/glxy](entrypoint/glxy/src/main.rs) | Dispatch the TUI, `session`, `executor`, `setup` and `debug` commands |
| [tui_frontend/tui](tui_frontend/tui/src) | Terminal UI and ACP session interaction |
| [backend/crates/acp-client](backend/crates/acp-client/src/glxy.rs) | TUI connection, notifications and permission requests |
| [backend/crates/glxy-acp](backend/crates/glxy-acp/src) | ACP server, session setup and tool routing |
| [backend/crates/glxy](backend/crates/glxy/src) | Agent, providers, backend configuration and session storage |
| [backend/crates/glxy-cli](backend/crates/glxy-cli/src) | Interactive provider setup and logging |
| [backend/crates/glxy-sdk](backend/crates/glxy-sdk/src/custom_requests.rs) | Custom ACP request and response types |
| [backend/crates/executor-protocol](backend/crates/executor-protocol/src) | JSON-RPC types for executor operations |
| [backend/crates/executor-client](backend/crates/executor-client/src) | Session server connection to an executor |
| [backend/crates/executor](backend/crates/executor/src) | Local process, filesystem and discovery tools |

The backend is a fork of Goose. Some upstream names remain in the code and
wire format. Follow [the ACP migration tracker](docs/acp-migration.md) for the
current interface between the TUI and the session server.

## Dependency ownership

Keep shared dependency versions in [Cargo.toml](Cargo.toml). The TUI, SDK
and backend use the same `agent-client-protocol` dependency and its re-exported
schema. The terminal and WebSocket
forks are selected through workspace patches. Run `just check-deps` after
lockfile changes. The [build guide](../docs/install.md#dependency-sources)
explains how to check for mixed sources and multiple versions.
