# Galaxy Code backend

The session server is a local fork of [Goose](https://github.com/aaif-goose/goose)
under the [Apache 2.0 license](LICENSE). The Rust packages build in the
[parent workspace](../README.md). Build the executable with
`cargo build --locked -p galaxy-code-cli` from `glxy/`.

- [The agent](crates/glxy/src/agents) owns model turns and tool approvals.
  [Session storage](crates/glxy/src/session) persists conversations in SQLite.
- [The ACP server](crates/glxy-acp/src/server.rs) handles TUI requests.
  [The SDK](crates/glxy-sdk/src/custom_requests.rs) defines extension types.
- [The tool router](crates/glxy-acp/src/tool_router) sends project operations
  to a [separate executor](crates/executor/src). See the
  [approval flow](../docs/command_execution_approval_flow.md).

See [startup instructions](../../docs/getting-started.md),
[configuration](../../docs/config.md) and [ACP status](../docs/acp-migration.md).
