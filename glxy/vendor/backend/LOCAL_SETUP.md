# Backend Local Setup

Vendored from the upstream backend source tree.

## Build

```bash
cd glxy
cargo build -p galaxy-code-cli
```

## Config

Local config lives in `glxy/vendor/backend/config/config.yaml`.
Custom providers live in `glxy/vendor/backend/config/custom_providers/`.

**Keys must be UPPERCASE.**

> **Note:** Do not use `~/.config/goose` for testing. Set `GOOSE_PATH_ROOT` as shown below to use this local config.

### Lemoande (local server at localhost:13305)

```yaml
GOOSE_PROVIDER: lemoande
GOOSE_MODEL: Qwen3.5-4B-GGUF
```

Provider definition:

```json
glxy/vendor/backend/config/custom_providers/lemoande.json
```

### Cursor-Agent

```yaml
GOOSE_PROVIDER: cursor-agent
GOOSE_MODEL: auto
CURSOR_AGENT_COMMAND: /var/home/mtjhrc/.local/bin/cursor-agent
```

## Launch

Always launch `glxy` with the vendored backend root exported first:

```bash
cd /var/home/mtjhrc/Dev/galaxy-code/t/main
export GOOSE_PATH_ROOT="$PWD/glxy/vendor/backend"
```

This matters because the integrated backend still reads Goose config, logs, and state from that root. Without `GOOSE_PATH_ROOT`, it falls back to the default per-user Goose directories instead of the vendored local setup.

### Backend server over Unix socket

Run the backend process:

```bash
./glxy/target/debug/glxy backend --socket /tmp/goose.sock
```

Then connect the TUI from another terminal:

```bash
cd /var/home/mtjhrc/Dev/galaxy-code/t/main
export GOOSE_PATH_ROOT="$PWD/glxy/vendor/backend"
./glxy/target/debug/glxy --goose-socket /tmp/goose.sock
```

## Quick checks

```bash
./glxy/target/debug/glxy --help
./glxy/target/debug/glxy backend --help
```

If model calls fail, check whether the local OpenAI-compatible server is actually listening:

```bash
curl http://localhost:13305/v1/models
```
