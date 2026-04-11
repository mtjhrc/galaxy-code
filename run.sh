#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
glxy_root="$repo_root/glxy"
goose_root="$repo_root/third_party/goose"

socket_path="${GOOSE_SOCKET:-/tmp/goose.sock}"
log_dir="${GOOSE_LOG_DIR:-/tmp/galaxy-code}"
backend_log="$log_dir/goose-backend.log"

mkdir -p "$log_dir"
rm -f "$socket_path"

cd "$repo_root"
export GOOSE_PATH_ROOT="$goose_root"

cargo build --manifest-path "$glxy_root/Cargo.toml" --bin glxy
cargo build --manifest-path "$goose_root/Cargo.toml" -p goose-cli --bin goose

"$goose_root/target/debug/goose" acp --socket "$socket_path" >"$backend_log" 2>&1 &
backend_pid=$!

cleanup() {
    kill "$backend_pid" >/dev/null 2>&1 || true
    wait "$backend_pid" >/dev/null 2>&1 || true
}
trap cleanup EXIT INT TERM

for _ in $(seq 1 100); do
    if [ -S "$socket_path" ]; then
        break
    fi
    sleep 0.1
done

if [ ! -S "$socket_path" ]; then
    echo "Goose backend did not create socket: $socket_path" >&2
    exit 1
fi

exec "$glxy_root/target/debug/glxy" --goose-socket "$socket_path" "$@"
