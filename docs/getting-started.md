# Starting Galaxy Code

[Build the binary](install.md) and run the commands below from `glxy/`.
The default launcher starts or reuses a local session server.

## Configure the provider

Run `./target/debug/glxy setup` on the session host. For a running local
inference server, choose [Find local models](config.md#find-local-models)
and confirm a chat model. For a hosted service, choose **Choose a provider
and model** and configure credentials. Keep the
same [backend configuration](config.md#session-server) when starting the
session server.

## Start a session

```sh
./target/debug/glxy
./target/debug/glxy --here
./target/debug/glxy --ssh alice@lab
```

Choose one command. Plain `glxy` starts chat. `--here` adds an executor in the
current directory. `--ssh` deploys an executor from the session server.
Both executors start in Ask. The session server owns them even after the
TUI exits. Use `/disconnect NAME` to stop one.

The launcher uses `$XDG_RUNTIME_DIR/glxy/session.sock` or a private
`glxy-<uid>` directory under the temporary directory. The server inherits
its environment at launch. Restart it to pick up changed credentials.
Stop it with SIGTERM to release its socket and all live sessions.

## Recover from startup errors

If the session server returns no model, run `./target/debug/glxy setup`
on the server host and select a provider and model. If the server uses
`--config`, pass the same file to setup. Reopen the TUI after saving.

If the session database moved or disappeared, close the clients and stop
the affected `glxy session` process before restoring any files. To keep
your history, restore the session directory from a consistent backup.
Launching `./target/debug/glxy` with no database starts a fresh history.

## Explicit sockets

Create a private directory for the sockets.

```sh
mkdir -p -m 700 .glxy
```

## Start the servers

For chat without executor tools, start only the session server and skip to
[connecting the TUI](#connect-the-tui).

```sh
./target/debug/glxy session --socket "$PWD/.glxy/session.sock"
```

For coding sessions, start an executor in another terminal. **A local executor runs
commands with your account's permissions.** Use an isolated environment if
you want to limit which files and commands the agent can access.

```sh
./target/debug/glxy executor --listen "unix://$PWD/.glxy/executor.sock"
```

## Connect the TUI

After the session socket appears, run the TUI in a new terminal.

```sh
./target/debug/glxy --glxy-socket "$PWD/.glxy/session.sock"
```

For a remote executor, type [`/ssh user@host`](config.md#ssh-executors)
or use an SSH alias. OpenSSH handles authentication and Galaxy deploys
the running binary automatically. You can skip starting a local executor.

Use `/connect local unix:///absolute/path/to/.glxy/executor.sock` for an
existing server-accessible socket. Alternatively, `/connect --here /absolute/path`
starts a new executor on the server host. When using the default local launcher,
`/connect --here` can omit the directory. Use `/executors` to see live IDs and
`/permissions` to configure approvals.

## Continue from another device

Quit the original TUI. From a phone, SSH into the same laptop account,
run `glxy` and choose the existing session with `/resume`. You can also forward
the server socket to a trusted client with OpenSSH Unix socket forwarding
and pass that endpoint to `--glxy-socket`. Protect both ends with private
directories. Access to the socket grants control over the server account.

One frontend controls a live session at a time. Different clients can use
different sessions concurrently. Closing a frontend leaves established SSH
connections, working directories, permissions, background jobs and agents
on the server. Operations needing an approval fail closed without a frontend.
Losing the server's own SSH link can terminate the remote executor.
Restarting the session server retains stored conversations and ends live
resources. Independently launched executors need separate shutdown.
