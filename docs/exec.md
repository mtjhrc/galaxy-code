# Sending a prompt from a script

Start a [session server](getting-started.md#start-the-servers) and use the
[SDK example](../glxy/backend/crates/glxy-sdk/examples/acp_client.rs)
from `glxy/` as its single client.

```sh
just acp-test-client "$PWD/.glxy/session.sock" "Summarize the task."
```

The example prints streamed text and cancels permission requests. The server
still applies its configured approval mode. Use a chat-only session if you
want to exclude executor tools. Start a new server for the next invocation.
