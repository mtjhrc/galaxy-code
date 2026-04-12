# Backend Local Setup

Vendored from the upstream backend source tree.

## Build

```bash
cd glxy
cargo build -p galaxy-code-cli
```

## Config

Local config lives in `glxy/backend/config/config.yaml`.
Custom providers live in `glxy/backend/config/custom_providers/`.

**Keys must be UPPERCASE.**

> **Note:** Do not use the default per-user config for testing. Set `GLXY_HOME` and `GALAXY_PATH_ROOT` as shown below to use this local config.

### Lemoande (local server at localhost:13305)

```yaml
GOOSE_PROVIDER: lemoande
GOOSE_MODEL: Qwen3.5-4B-GGUF
```

Provider definition:

```json
glxy/backend/config/custom_providers/lemoande.json
```

### Cursor-Agent

```yaml
GOOSE_PROVIDER: cursor-agent
GOOSE_MODEL: auto
CURSOR_AGENT_COMMAND: /var/home/mtjhrc/.local/bin/cursor-agent
```

## Launch

Always launch `glxy` with the backend root exported first:

```bash
cd /var/home/mtjhrc/Dev/galaxy-code/t/main
export GLXY_HOME="$PWD/glxy/.glxy"
export GALAXY_PATH_ROOT="$PWD/glxy/backend"
```

This matters because the integrated backend reads config, logs, and state from that root. Without `GALAXY_PATH_ROOT`, it falls back to the default per-user Galaxy directories instead of the local setup.

### Backend server over Unix socket

Run the backend process:

```bash
./glxy/target/debug/glxy backend --socket /tmp/glxy.socket
```

Then connect the TUI from another terminal:

```bash
cd /var/home/mtjhrc/Dev/galaxy-code/t/main
export GLXY_HOME="$PWD/glxy/.glxy"
export GALAXY_PATH_ROOT="$PWD/glxy/backend"
./glxy/target/debug/glxy --goose-socket /tmp/glxy.socket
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
