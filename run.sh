#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
glxy_root="$repo_root/glxy"
socket_path="${GLXY_SOCKET_PATH:-}"
runtime_root="${GLXY_LOCAL_RUNTIME_ROOT:-$repo_root/.local/glxy-dev}"
log_dir="${GLXY_LOG_DIR:-$runtime_root/logs}"
backend_log="$log_dir/backend.log"

mkdir -p "$log_dir"

if [ -z "$socket_path" ]; then
    echo "Set GLXY_SOCKET_PATH to the backend socket path." >&2
    exit 1
fi

cd "$glxy_root"
export GLXY_HOME="${GLXY_HOME:-$runtime_root/home}"
export GALAXY_PATH_ROOT="${GALAXY_PATH_ROOT:-$runtime_root/path-root}"
mkdir -p "$GLXY_HOME"
mkdir -p "$GALAXY_PATH_ROOT"
mkdir -p "$(dirname "$socket_path")"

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

echo "backend log: $backend_log"
exec "$glxy_root/target/debug/glxy" --glxy-socket "$socket_path" "$@"
