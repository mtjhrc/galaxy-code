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

Run `just test` for the whole Rust workspace, including doctests. It builds
the debug CLI automatically. For a build before testing, use `just build`.
This builds `glxy` and the integration targets named `all` together so
Cargo selects the same dependency features as the full suite. A CLI-only
build can compile a second set of dependencies with fewer features.

The test profile inherits the incremental development profile. Both omit
debug symbols by default. To get line numbers in backtraces, export
`CARGO_PROFILE_DEV_DEBUG=line-tables-only` for both commands. Changing this
setting causes a rebuild.

To run just the executor integration cases, use
`cargo test --locked -p galaxy-code-cli --test all executor::`. These tests
launch the CLI built by Cargo for the same package.

Use a package name from the crate's `Cargo.toml`. For example, to test
changes to the TUI, run the following from `glxy/`.

```sh
cargo test -p galaxy-code-tui
```

The [justfile](../justfile) provides `just fix -p galaxy-code-tui` for Clippy
fixes and `just fmt` for formatting. See the [contributor instructions](../AGENTS.md)
for test scope, snapshot review and the order of checks.

The TUI tests include rendering snapshots, terminal input and replay
checks. They do not require a running session server. The executor request
test binds a temporary Unix socket. Run it independently with
`cargo test --locked -p galaxy-code-tui --test all executor_requests`.
The [planned Termlens tests](../ACP_DELEGATION_TODO.md#test-coverage)
will exercise the built binary through a PTY.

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
