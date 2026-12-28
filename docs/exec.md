# Sending a prompt from a script

Start a [session server](getting-started.md#start-the-servers) and use the
[SDK example](../glxy/backend/crates/glxy-sdk/examples/acp_client.rs)
from `glxy/` as its single client.

```sh
just acp-test-client "$PWD/.glxy/session.sock" "Summarize the task."
```

The example prints streamed text and cancels permission requests. The server
checks [executor permissions](config.md#executor-permissions) and static
MCP rules independently. Omit `--executors-config` to start without
executors. Start a new server for the next invocation.
