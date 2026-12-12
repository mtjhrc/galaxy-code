# ACP integration status

The [TUI session code](../tui_frontend/tui/src/acp_session.rs) uses SACP to
talk to [the session server](../backend/crates/glxy-acp/src/server.rs) over a
Unix socket. The [client](../backend/crates/acp-client/src/glxy.rs) opens
the connection, forwards notifications and handles permission requests.

## Current requests

| Operation | ACP method | Current behavior |
| --- | --- | --- |
| Connect | `initialize` | Negotiate the protocol version and client capabilities |
| Start | `session/new` | Create a persisted thread and start agent setup |
| Browse | `session/list` | Populate the resume picker with session metadata |
| Resume | `session/load` | Replay history through `session/update` notifications |
| Set approval mode | `session/set_mode` | Send the selected policy when starting a session |
| Select provider or model | `session/set_config_option` | Read choices from session config options and apply overrides |
| Prompt | `session/prompt` | Send text and use the response to finish the turn |
| Stream | `session/update` | Render message chunks, tool calls, output and plans |
| Ask for permission | `session/request_permission` | Forward the decision from the TUI to the pending request |
| Interrupt | `session/cancel` | Send a notification and await the prompt result |
| Manage executors | `_glxy/executor/connect`, `_glxy/executor/disconnect`, `_glxy/executor/list` | Update or inspect the server registry |

The TUI uses [SDK request and response types](../backend/crates/glxy-sdk/src/custom_requests.rs)
for all three executor operations. The [socket regression test](../tui_frontend/tui/tests/executor_requests.rs)
checks that malformed replies surface as errors and leave the connection usable.
The [Unix transport](../backend/crates/glxy-acp/src/transport/unix.rs) accepts
one client, removes its socket after accepting and exits on client EOF.

## Remaining migration work

- [ ] Use the backend's fork handler for the TUI fork action. The TUI currently
  creates a new session and discards the source ID. Verify copied messages,
  a distinct session ID and an unchanged source conversation.
- [ ] Send `session/close` on release. The backend can drop its in-memory
  session while retaining saved history. The TUI unsubscribe method is empty.
- [ ] Remove synthetic `TurnLifecycleEvent` messages. Track the prompt's
  actual request, response and failure against its own session. Check
  cancellation, switching sessions during a turn and late replies.
- [ ] Remove the dependency on UUID parsing in TUI session routing. Treat ACP
  session IDs as opaque strings.

See the [TUI backlog](../../ACP_DELEGATION_TODO.md) for missing features and
the [project overview](../../README.md#implementation-status) for executor limits.

## Protocol rules

Use the [checked-in ACP schema](../../STANDARD_ACP_PROTOCOL_MUST_FOLLOW_DO_NOT_MODIFY_THIS_FILE.json)
and SACP types directly. For operations outside the standard, define project
methods under `_glxy/` and use `_meta` for additional data on standard messages.
Several inherited extension methods still use `_goose/`. Update the client,
server, SDK and generated schemas together when changing a method. Do not
add aliases, compatibility shims or support for the former app-server protocol.

After changing a custom request, run
`cargo run -p glxy-acp --bin generate-acp-schema` from `glxy/` and review
[the method list](../backend/crates/glxy-acp/acp-meta.json) and
[the extension schema](../backend/crates/glxy-acp/acp-schema.json).
