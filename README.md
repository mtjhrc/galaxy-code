# Galaxy Code CLI

This repository currently contains the Rust implementation of Galaxy Code CLI.

## Workspace

- [`glxy/`](./glxy) is the main Cargo workspace and contains the TUI, CLI, app server, and supporting crates.
- [`docs/`](./docs) contains the product and implementation docs we are keeping around while the fork evolves.

## Quickstart

Build the CLI from source:

```shell
cd glxy
RUSTUP_TOOLCHAIN=stable cargo build -p galaxy-code-cli
```

Run the built CLI:

```shell
cd glxy
./target/debug/glxy --help
```

## Docs

- [Installing & building](./docs/install.md)
- [Configuration](./docs/config.md)
- [Getting started](./docs/getting-started.md)
