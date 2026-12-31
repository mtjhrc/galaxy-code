# Session commands

Type `/` in the TUI to see available commands.

| Command | Effect |
| --- | --- |
| `/new` | Start a new conversation |
| `/resume` | Choose a saved conversation |
| `/agent` or `/subagents` | [Switch conversations](agent-switcher.md) and message a team member directly |
| `/model` | Browse the model choices supplied by the session server |
| `/executors` | Show the session's connected executors, routes and working directories |
| `/cd NAME PATH` | Change the working directory on that live executor |
| `/ssh [user@]host` | [Deploy and attach an executor over OpenSSH](config.md#ssh-executors) |
| `/connect NAME URI` | Open the executor socket on the session server |
| `/connect --here [--name NAME] [DIR]` | Start an executor on the session server |
| `/connect --ssh DEST` | Start a managed SSH executor from the session server |
| `/disconnect NAME` | Detach the executor and its dependent connections |
| `/permissions` | Change the approval policy for a live executor |
| `/quit` or `/exit` | Leave the TUI |

[Executor changes](config.md#executors) apply immediately to this session.
Some inherited commands still lack backend support. See the
[TUI backlog](../ACP_DELEGATION_TODO.md).
