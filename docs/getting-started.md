# Starting Galaxy Code

[Build the binary](install.md) and run the commands below from `glxy/`.
Use separate terminals in the same workspace. Each server runs in the foreground.

## Configure the provider

Run `./target/debug/glxy setup` on the session host. For a running local
inference server, choose [Find local models](config.md#find-local-models)
and confirm a chat model. For a hosted service, choose **Choose a provider
and model** and configure credentials. Keep the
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

To attach a local executor, type `/connect local unix:///absolute/path/to/.glxy/executor.sock`
using the URI from the executor terminal. If the socket is on the TUI machine,
use `/connect --local local unix:///absolute/path/to/.glxy/executor.sock`
to forward it over ACP. Check the connection with
`/executors` and set its approval policy with `/permissions`. Each new
session starts without executors.

Use `/model` to see the model choices. Use `/new` to start another conversation or `/resume` to
choose a saved session. The socket server accepts one TUI connection.
The server removes its socket after accepting that connection and exits when
the client closes it. Start the server again before reconnecting. If a
previous run stopped before accepting a client, use a fresh socket path.
The server refuses to overwrite an existing path.
Stop the executor separately when you are finished.
