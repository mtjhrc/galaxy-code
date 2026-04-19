#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
glxy_root="$repo_root/glxy"
runtime_root="${GLXY_LOCAL_RUNTIME_ROOT:-$repo_root/.local/glxy-dev}"
log_dir="${GLXY_LOG_DIR:-$runtime_root/logs}"
backend_log="$log_dir/backend.log"
socket_path="${GLXY_SOCKET_PATH:-$runtime_root/glxy.sock}"

mkdir -p "$log_dir"

cd "$glxy_root"
export GLXY_HOME="${GLXY_HOME:-$runtime_root/home}"
export GALAXY_PATH_ROOT="${GALAXY_PATH_ROOT:-$runtime_root/path-root}"
mkdir -p "$GLXY_HOME"
mkdir -p "$GALAXY_PATH_ROOT"
mkdir -p "$(dirname "$socket_path")"

# Seed a default dev config if none exists.
if [ ! -f "$GLXY_HOME/config.toml" ]; then
    cp "$repo_root/dev-config.toml" "$GLXY_HOME/config.toml"
    echo "seeded $GLXY_HOME/config.toml from dev-config.toml"
fi

# Seed the lemonade custom provider for the backend (goose).
custom_providers_dir="$GALAXY_PATH_ROOT/config/custom_providers"
mkdir -p "$custom_providers_dir"
if [ ! -f "$custom_providers_dir/lemonade.json" ]; then
    cat > "$custom_providers_dir/lemonade.json" <<'PROVIDER'
{
  "name": "lemonade",
  "engine": "openai",
  "display_name": "Lemonade (local)",
  "description": "Local models via Lemonade server",
  "api_key_env": "",
  "base_url": "http://localhost:13305/v1/chat/completions",
  "models": [],
  "supports_streaming": true,
  "requires_auth": false,
  "dynamic_models": true,
  "skip_canonical_filtering": true
}
PROVIDER
    echo "seeded lemonade provider in $custom_providers_dir"
fi

# Backend (goose) provider defaults – override via env as needed.
export GOOSE_PROVIDER="${GOOSE_PROVIDER:-lemonade}"
export GOOSE_MODEL="${GOOSE_MODEL:-Qwen3-4B-Instruct-2507-GGUF}"

cargo build -q -p galaxy-code-cli 2>"$log_dir/build.log"

rm -f "$socket_path"

setsid "$glxy_root/target/debug/glxy" backend --socket "$socket_path" \
    </dev/null >"$backend_log" 2>&1 &
backend_pid=$!

cleanup() {
    if kill -0 "$backend_pid" >/dev/null 2>&1; then
        kill "$backend_pid" >/dev/null 2>&1 || true
        wait "$backend_pid" 2>/dev/null || true
    fi
}

trap cleanup EXIT INT TERM

for _ in $(seq 1 50); do
    if [ -S "$socket_path" ]; then
        break
    fi
    sleep 0.1
done

if [ ! -S "$socket_path" ]; then
    echo "backend did not create socket: $socket_path" >&2
    echo "backend log: $backend_log" >&2
    exit 1
fi

echo "backend stderr: $backend_log"
echo "backend logs:   $GALAXY_PATH_ROOT/state/logs/cli/"
exec "$glxy_root/target/debug/glxy" --glxy-socket "$socket_path" "$@"
