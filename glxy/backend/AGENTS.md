# Backend development

Follow the [repository instructions](../../AGENTS.md) for workspace checks,
Rust conventions, and the boundaries between TUI, session server and executor.
See the [crate map](../README.md) for paths. The executable starts at
[entrypoint/glxy](../entrypoint/glxy/src/main.rs).

## Workflow

Run commands from `glxy/`. Run build, test and lint commands when requested
by the user or required by the repository instructions.

- Use `cargo add -p <package>` and `cargo remove -p <package>` to manage dependencies.
- Build with `cargo build --locked -p galaxy-code-cli`. Prefer focused tests,
  for example `cargo test --locked -p glxy-acp`. Prefer the crate's `tests/`
  directory for integration tests.
- Run `just write-acp-extensions` when changing the custom ACP schema.
- Run `just fix -p <package>` and `just fmt` as directed by the root instructions.
  Never skip formatting or merge without running Clippy.
- Sign off commits with `git commit -s` for the DCO.

## Code quality

- Implement providers using the [Provider trait](crates/glxy/src/providers/base.rs).
  External MCP servers use static stdio/Streamable HTTP configuration or dynamic
  executor attachments; the session server does not bundle built-in MCP servers.
- Use `anyhow::Result` for application errors. Add context only when it
  conveys information missing from the original error.
- Prefer clear names and Rust's type system. Keep required values required.
  Default boolean settings to false and avoid optional booleans.
- Explain non-obvious decisions and algorithms. Avoid comments that repeat
  operations, getters, setters, constructors or standard idioms.
- Keep logging concise. Limit new log entries to errors and security events.
