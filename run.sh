#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
glxy_root="$repo_root/glxy"
socket_path="${GLXY_SOCKET_PATH:-${GOOSE_SOCKET:-}}"
log_dir="${GLXY_LOG_DIR:-${GOOSE_LOG_DIR:-$glxy_root/.logs}}"
backend_log="$log_dir/backend.log"

mkdir -p "$log_dir"

if [ -z "$socket_path" ]; then
    echo "Set GLXY_SOCKET_PATH or GOOSE_SOCKET to the Goose socket path." >&2
    exit 1
fi

cd "$glxy_root"
export GOOSE_PATH_ROOT="$glxy_root/vendor/backend"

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
exec "$glxy_root/target/debug/glxy" --goose-socket "$socket_path" "$@"
