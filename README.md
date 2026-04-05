# Codex CLI

This repository currently contains the Rust implementation of Codex CLI.

## Workspace

- [`codex-rs/`](./codex-rs) is the main Cargo workspace and contains the TUI, CLI, app server, and supporting crates.
- [`docs/`](./docs) contains the product and implementation docs we are keeping around while the fork evolves.

## Quickstart

Build the CLI from source:

```shell
cd codex-rs
RUSTUP_TOOLCHAIN=stable cargo build -p codex-cli
```

Run the built CLI:

```shell
cd codex-rs
./target/debug/codex --help
```

## Docs

- [Installing & building](./docs/install.md)
- [Configuration](./docs/config.md)
- [Getting started](./docs/getting-started.md)
