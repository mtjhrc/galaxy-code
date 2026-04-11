# Backend Local Setup

Vendored from the upstream backend source tree.

## Build

```bash
cd glxy/vendor/backend
cargo build --release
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

Always launch Goose with the vendored root exported first:

```bash
cd /var/home/mtjhrc/Dev/galaxy-code/t/main
export GOOSE_PATH_ROOT="$PWD/glxy/vendor/backend"
```

This matters because Goose writes logs and state on startup. Without `GOOSE_PATH_ROOT`, it falls back to the default per-user Goose directories instead of the vendored local setup.

### Basic CLI smoke test

If the Lemoande server is already running on `http://localhost:13305`, this is the simplest verification path:

```bash
./glxy/vendor/backend/target/release/goose run --no-session -t "Reply with exactly: goose ok"
```

### Interactive CLI

```bash
./glxy/vendor/backend/target/release/goose session
```

### Separate backend process for a frontend

Run Goose as a long-lived server over HTTP/WebSocket:

```bash
./glxy/vendor/backend/target/release/goose serve --host 127.0.0.1 --port 3284
```

ACP over stdio is also available if the frontend wants to launch and own the backend process directly:

```bash
./glxy/vendor/backend/target/release/goose acp
```

## Quick checks

```bash
./glxy/vendor/backend/target/release/goose --help
./glxy/vendor/backend/target/release/goose serve --help
./glxy/vendor/backend/target/release/goose acp --help
```

If model calls fail, check whether the local OpenAI-compatible server is actually listening:

```bash
curl http://localhost:13305/v1/models
```
