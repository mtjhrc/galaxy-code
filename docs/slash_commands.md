# Session commands

Type `/` in the TUI to see available commands.

| Command | Effect |
| --- | --- |
| `/new` | Start a new conversation |
| `/resume` | Choose a saved conversation |
| `/model` | Browse the model choices supplied by the session server |
| `/executors` | Show the server's connected executors |
| `/connect NAME URI` | Add or replace a named executor using a Unix socket URI |
| `/disconnect NAME` | Remove an executor from the server registry |
| `/quit` or `/exit` | Leave the TUI |

Start a new conversation after changing the [executor registry](config.md#executors).
An existing session retains its connections. Some inherited commands still
lack backend support. See [the TUI backlog](../ACP_DELEGATION_TODO.md).
