set working-directory := "glxy"
set positional-arguments

# Display help
help:
    just -l

# `glxy`
alias c := glxy
glxy *args:
    cargo run --bin glxy -- "$@"

# Run the CLI version of the file-search crate.
file-search *args:
    cargo run --bin galaxy-code-file-search -- "$@"

# Send a prompt to a running session server over a Unix socket.
acp-test-client socket prompt:
    cargo run -p glxy-sdk --example acp_client -- "$@"

# Check the lockfile and reject duplicate sources for the same package.
check-deps:
    cargo tree --locked --workspace --depth 0 > /dev/null
    python3 scripts/check_dependency_sources.py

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

# Build glxy and run the end-to-end tests in tests/. Arguments go to the runner.
e2e *args:
    cargo build --locked -p galaxy-code-cli
    cargo run --locked --manifest-path ../tests/Cargo.toml -- "$@"

# Regenerate the session server's custom ACP schema and method list.
write-acp-extensions:
    cargo run -p glxy-acp --bin generate-acp-schema > /dev/null

# Regenerate vendored ACP protocol schema artifacts.
write-acp-schema *args:
    cargo run -p galaxy-code-acp-protocol --bin write_schema_fixtures -- "$@"

write-hooks-schema:
    cargo run -p galaxy-code-hooks --bin write_hooks_schema_fixtures

# Tail logs from the state SQLite database
log *args:
    if [ "${1:-}" = "--" ]; then shift; fi; cargo run -p galaxy-code-state --bin logs_client -- "$@"
