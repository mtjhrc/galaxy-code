set working-directory := "glxy"
set positional-arguments

# Display help
help:
    just -l

# `glxy`
alias c := glxy
glxy *args:
    cargo run --bin glxy -- "$@"

# `glxy exec`
exec *args:
    cargo run --bin glxy -- exec "$@"

# Build glxy and run a live OpenAI-backed smoke test.
smoke-openai prompt='Reply with exactly: API smoke test OK':
    cargo build -p galaxy-code-cli
    ./target/debug/glxy exec --color never --output-last-message /tmp/galaxy-code-smoke-last.txt "{{prompt}}"
    cat /tmp/galaxy-code-smoke-last.txt

# Start galaxy-code-exec-server and run galaxy-code-tui.
[no-cd]
tui-with-exec-server *args:
    ./scripts/run_tui_with_exec_server.sh "$@"

# Run the CLI version of the file-search crate.
file-search *args:
    cargo run --bin galaxy-code-file-search -- "$@"

# Build the CLI and run the app-server test client
app-server-test-client *args:
    cargo build -p galaxy-code-cli
    cargo run -p galaxy-code-app-server-test-client -- --glxy-bin ./target/debug/glxy "$@"

# format code
fmt:
    cargo fmt -- --config imports_granularity=Item 2>/dev/null

fix *args:
    cargo clippy --fix --tests --allow-dirty "$@"

clippy *args:
    cargo clippy --tests "$@"

install:
    rustup show active-toolchain
    cargo fetch

# Run `cargo nextest` since it's faster than `cargo test`, though including
# --no-fail-fast is important to ensure all tests are run.
#
# Run `cargo install cargo-nextest` if you don't have it installed.
# Prefer this for routine local runs. Workspace crate features are banned, so
# there should be no need to add `--all-features`.
test:
    cargo nextest run --no-fail-fast

# Run the MCP server
mcp-server-run *args:
    cargo run -p galaxy-code-mcp-server -- "$@"

# Regenerate the json schema for config.toml from the current config types.
write-config-schema:
    cargo run -p galaxy-code-core --bin galaxy-code-write-config-schema

# Regenerate vendored app-server protocol schema artifacts.
write-app-server-schema *args:
    cargo run -p galaxy-code-app-server-protocol --bin write_schema_fixtures -- "$@"

[no-cd]
write-hooks-schema:
    cargo run --manifest-path ./glxy/Cargo.toml -p galaxy-code-hooks --bin write_hooks_schema_fixtures

# Tail logs from the state SQLite database
log *args:
    if [ "${1:-}" = "--" ]; then shift; fi; cargo run -p galaxy-code-state --bin logs_client -- "$@"
