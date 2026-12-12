#!/usr/bin/env bash
set -euo pipefail
umask 077

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
glxy_root="$repo_root/glxy"
runtime_root="$(realpath -m "${GLXY_LOCAL_RUNTIME_ROOT:-$repo_root/.local/glxy-dev}")"
log_dir="${GLXY_LOG_DIR:-$runtime_root/logs}"
session_log="$log_dir/session.log"
executor_log="$log_dir/executor.log"
# Match the dev box's glibc and OpenSSL when running the host-built binary.
executor_image="${GLXY_EXECUTOR_IMAGE:-registry.fedoraproject.org/fedora:45}"

if [[ -n "${GLXY_SOCKET_PATH:-}" && ( -e "$GLXY_SOCKET_PATH" || -L "$GLXY_SOCKET_PATH" ) ]]; then
    echo "Session socket path is already in use: $GLXY_SOCKET_PATH" >&2
    exit 1
fi

export GLXY_HOME="${GLXY_HOME:-$runtime_root/home}"
export GALAXY_PATH_ROOT="${GALAXY_PATH_ROOT:-$runtime_root/path-root}"
mkdir -p "$runtime_root" "$log_dir" "$GLXY_HOME" "$GALAXY_PATH_ROOT"

# Seed a default dev config if none exists.
if [ ! -f "$GLXY_HOME/config.toml" ]; then
    cp "$repo_root/dev-config.toml" "$GLXY_HOME/config.toml"
    echo "seeded $GLXY_HOME/config.toml from dev-config.toml"
fi

# Persist the dev default once. The server creates an empty config on first
# use, so setting a provider only in the first process would lose it on restart.
backend_config="$GALAXY_PATH_ROOT/config/config.yaml"
if [[ ! -e "$backend_config" && ! -e "$backend_config.bak" ]]; then
    : "${GLXY_MODEL:?Set GLXY_MODEL to a model available from your provider}"
    if [[ -z "${GLXY_PROVIDER:-}" ]]; then
        mkdir -p "$GALAXY_PATH_ROOT/config"
        (set -C; printf 'GLXY_PROVIDER: lemonade\n' >"$backend_config")
    fi
fi

# Seed the Lemonade custom provider for the session server.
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

if ! (cd "$glxy_root" && cargo build --locked -q -p galaxy-code-cli) 2>"$log_dir/build.log"; then
    cat "$log_dir/build.log" >&2
    exit 1
fi
target_dir="${CARGO_TARGET_DIR:-target}"
if [[ "$target_dir" != /* ]]; then
    target_dir="$glxy_root/$target_dir"
fi
glxy_bin="$target_dir/debug/glxy"

# Only the executor socket directory is writable by the container. Keep the
# session socket, credentials, config and logs outside its mount.
run_dir="$(mktemp -d "$runtime_root/run.XXXXXXXX")"
socket_path="${GLXY_SOCKET_PATH:-$run_dir/glxy.sock}"
executor_dir="$run_dir/executor"
executor_socket_path="$executor_dir/glxy.sock"
executors_config="$run_dir/executors.toml"
session_pid=""
executor_id=""

cleanup() {
    if [[ -n "$session_pid" ]]; then
        kill "$session_pid" 2>/dev/null || true
        wait "$session_pid" 2>/dev/null || true
        if [[ -z "${GLXY_SOCKET_PATH:-}" && -S "$socket_path" ]]; then
            rm -f "$socket_path"
        fi
    fi
    if [[ -n "$executor_id" ]]; then
        distrobox-host-exec podman logs "$executor_id" >>"$executor_log" 2>&1 || true
        distrobox-host-exec podman rm -f "$executor_id" >/dev/null
    fi
    rm -f "$executor_socket_path" "$executors_config"
    rmdir "$executor_dir" "$run_dir"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$executor_dir" "$(dirname "$socket_path")"
# Escape the absolute path for a TOML basic string.
uri="unix://$executor_socket_path"
uri="${uri//\\/\\\\}"
uri="${uri//\"/\\\"}"
printf '[[executor]]\nname = "local"\nuri = "%s"\n' "$uri" >"$executors_config"

if ! executor_id="$(distrobox-host-exec podman run -d \
    -v "$glxy_bin:/usr/local/bin/glxy:ro,z" \
    -v "$executor_dir:/run/glxy:z" \
    "$executor_image" \
    /usr/local/bin/glxy executor --listen unix:///run/glxy/glxy.sock \
    2>"$executor_log")"; then
    cat "$executor_log" >&2
    exit 1
fi

echo "executor container: $executor_id"
echo "executor log:       $executor_log"
for _ in {1..50}; do
    if [[ -S "$executor_socket_path" ]]; then
        break
    fi
    sleep 0.1
done
if [[ ! -S "$executor_socket_path" ]]; then
    echo "Executor did not create $executor_socket_path. See $executor_log" >&2
    exit 1
fi

if [[ -e "$socket_path" || -L "$socket_path" ]]; then
    echo "Session socket path is already in use: $socket_path" >&2
    exit 1
fi
setsid "$glxy_bin" session \
    --socket "$socket_path" \
    --executors-config "$executors_config" \
    </dev/null >"$session_log" 2>&1 &
session_pid=$!

for _ in {1..50}; do
    if [[ -S "$socket_path" ]] || ! kill -0 "$session_pid" 2>/dev/null; then
        break
    fi
    sleep 0.1
done
if [[ ! -S "$socket_path" ]]; then
    echo "Session server did not create $socket_path. See $session_log" >&2
    exit 1
fi

echo "session stderr: $session_log"
echo "session logs:   $GALAXY_PATH_ROOT/state/logs/cli/"
"$glxy_bin" --glxy-socket "$socket_path" "$@"
