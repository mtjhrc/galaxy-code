# Starting Galaxy Code

[Build the binary](install.md) and run the commands below from `glxy/`.
Use separate terminals in the same workspace. Each server runs in the foreground.

## Configure the provider

Run `./target/debug/glxy setup` once to select a provider and model. Keep the
same [backend configuration](config.md#session-server) when starting the
session server. Create a private directory for the sockets.

```sh
mkdir -p -m 700 .glxy
```

## Start the servers

For chat without executor tools, start only the session server and skip to
[connecting the TUI](#connect-the-tui).

```sh
./target/debug/glxy session --socket "$PWD/.glxy/session.sock"
```

For coding sessions, start the executor first. **A local executor runs
commands with your account's permissions.** Use an isolated environment if
you want to limit which files and commands the agent can access.

```sh
./target/debug/glxy executor --listen "unix://$PWD/.glxy/executor.sock"
```

Wait for the executor to print the socket URI. In another terminal, write
the example [executor configuration](config.md#executors) and start the
session server with it.

```sh
cat > .glxy/example-executors.toml <<EOF
[[executor]]
name = "local"
uri = "unix://$PWD/.glxy/executor.sock"
EOF
./target/debug/glxy session --socket "$PWD/.glxy/session.sock" \
  --executors-config .glxy/example-executors.toml
```

## Connect the TUI

After the session socket appears, run the TUI in a new terminal.

```sh
./target/debug/glxy --glxy-socket "$PWD/.glxy/session.sock"
```

Try `/executors` to check the registry and `/model` to see the session's
model choices. Use `/new` to start another conversation or `/resume` to
choose a saved session. The socket server accepts one TUI connection.
The server removes its socket after accepting that connection and exits when
the client closes it. Start the server again before reconnecting. If a
previous run stopped before accepting a client, use a fresh socket path.
The server refuses to overwrite an existing path.
Stop the executor separately when you are finished.

## Distrobox development launcher

From the repository root, `./run.sh` builds the CLI in Distrobox and starts
an executor with host Podman via `distrobox-host-exec`. It connects the session
server and TUI and cleans up the container on exit. The container mounts only the
read-only binary and a private socket directory.
Use the local executor instructions above to work on files in the checkout.

On a fresh dev home, export `GLXY_MODEL` with the ID of an available model.
The default provider is a local Lemonade server on port 13305. To use
another provider, export `GLXY_PROVIDER` and its credentials as well.
Keep these variables set for subsequent runs or configure the same backend
home with `glxy setup`.

The dev root defaults to `.local/glxy-dev`. It contains `home/` for the TUI,
`path-root/` for the backend and `logs/` for build and process logs. Existing
settings are preserved. Check `home/config.toml` for old model overrides.
Use `GLXY_LOCAL_RUNTIME_ROOT` to change the root. Set `GLXY_EXECUTOR_IMAGE`
to change the Fedora 45 image if the executable requires different libraries.
