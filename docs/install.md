# Building Galaxy Code

Use a Unix environment with rustup, a C/C++ toolchain, CMake, pkg-config
and OpenSSL development headers. Run Cargo from
the [workspace](../glxy/) so rustup selects the
[pinned toolchain and components](../glxy/rust-toolchain.toml).

```sh
cd glxy
rustup show active-toolchain
cargo build --locked -p galaxy-code-cli
./target/debug/glxy --help
```

These examples assume Cargo's default target directory. See
[getting started](getting-started.md) for provider setup and startup order.

## Development checks

Use a package name from the crate's `Cargo.toml`. For example, to test
changes to the TUI, run the following from `glxy/`.

```sh
cargo test -p galaxy-code-tui
```

The [justfile](../justfile) provides `just fix -p galaxy-code-tui` for Clippy
fixes and `just fmt` for formatting. See the [contributor instructions](../AGENTS.md)
for test scope, snapshot review and the order of checks.

The TUI package still has tests that import removed Codex APIs. Until
[those fixtures are ported](../ACP_DELEGATION_TODO.md#test-coverage), run
`cargo test --locked -p galaxy-code-tui --test executor_requests` to check
executor request handling independently. The CLI and ACP server tests use
local sockets and temporary storage.

## Dependency sources

Run `just check-deps` with Python 3.11 or newer. It checks Cargo's locked
workspace resolution and reports packages split across paths, Git revisions
or registries. If you need a fork, select it consistently from
[the workspace manifest](../glxy/Cargo.toml) and update
[the lockfile](../glxy/Cargo.lock) and [Nix hashes](../glxy/default.nix).
Multiple versions from one registry can remain when different APIs are
required. Review them with `cargo tree --workspace --duplicates`.

## TUI logs

The TUI writes `logs/galaxy-code-tui.log` under its
[configuration directory](config.md#terminal-interface). Use `RUST_LOG`
to change the log filter for a process. For example, set
`RUST_LOG=galaxy_code_tui=debug` when launching the TUI.
