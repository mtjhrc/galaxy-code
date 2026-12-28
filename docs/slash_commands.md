# Session commands

Type `/` in the TUI to see available commands.

| Command | Effect |
| --- | --- |
| `/new` | Start a new conversation |
| `/resume` | Choose a saved conversation |
| `/model` | Browse the model choices supplied by the session server |
| `/executors` | Show the session's connected executors and routes |
| `/ssh [user@]host` | [Deploy and attach an executor over OpenSSH](config.md#ssh-executors) |
| `/connect NAME URI` | Attach a new executor using a Unix socket URI |
| `/disconnect NAME` | Detach the executor and its dependent connections |
| `/permissions` | Change the approval policy for a live executor |
| `/quit` or `/exit` | Leave the TUI |

[Executor changes](config.md#executors) apply immediately to this session.
Some inherited commands still lack backend support. See the
[TUI backlog](../ACP_DELEGATION_TODO.md).
