# ACP integration status

The [TUI session code](../tui_frontend/tui/src/acp_session.rs) uses ACP v1 to
talk to [the session server](../backend/crates/glxy-acp/src/server.rs) over a
Unix socket. The [client](../backend/crates/acp-client/src/glxy.rs) opens
the connection, forwards notifications and handles permission requests.

The workspace uses the [Rust SDK](https://docs.rs/agent-client-protocol/5.9.0/agent_client_protocol/)
at 5.9.0 and its re-exported schema at 1.25.0. Both endpoints select v1.
Fork and end-of-turn token reporting require unstable SDK features. The local socket
and executor registry are specific to Galaxy Code. A stdio editor cannot
launch this session server directly as an ACP subprocess.

The local `galaxy-code-acp-protocol` crate still contains inherited Codex
types used in UI events and executor RPC. The SDK defines the session wire types.

## Current requests

| Operation | ACP method | Current behavior |
| --- | --- | --- |
| Connect | `initialize` | Negotiate the protocol version and client capabilities |
| Start | `session/new` | Create a persisted thread and start agent setup |
| Browse | `session/list` | Filter by working directory when supplied and populate the resume picker |
| Resume | `session/load` | Replay text, image attachments and tool results through `session/update` notifications |
| Follow a team | `session/update` | Clients advertising `subagents` receive child associations, live state, directed messages and transcript replay for all descendants |
| Message a child | `_glxy/agent/message` | Address a child through the attached root with [queue or steer delivery](../../docs/agent-switcher.md) |
| Select provider or model | `session/set_config_option` | Read choices from session config options and apply overrides |
| Refresh model choices | `_glxy/session/models` | Send `sessionId` to read `provider`, `current` and the merged list of raw `models` without changing the selection |
| List model tools | `_glxy/tools` | Return the session tool catalog without internal owner metadata |
| Update a live provider | `_glxy/session/provider/update` | Apply a provider/model override and return refreshed config options |
| List providers | `_glxy/providers/list` | Return registered providers and the config-default sentinel |
| Read or edit non-secret config | `_glxy/config/read`, `_glxy/config/upsert`, `_glxy/config/remove` | Explicit trusted-client access to backend config; frontends do not read the file directly |
| Check or edit secrets | `_glxy/secret/check`, `_glxy/secret/upsert`, `_glxy/secret/remove` | Check existence without returning the value, or write/remove a named secret; storage errors are returned |
| Export or import a session | `_glxy/session/export`, `_glxy/session/import` | Transfer persisted session JSON through the trusted client |
| Archive or unarchive a session | `_glxy/session/archive`, `_glxy/session/unarchive` | Soft-delete or restore a thread and detach live team resources when archiving |
| Change the session working directory | `_glxy/working_dir/update` | Validate and persist the directory, then update MCP roots |
| Prompt | `session/prompt` | Send text and inline [image blocks](model-tools.md#image-inputs) when the server advertises image prompts |
| Stream | `session/update` | Render message chunks, tool calls, output and plans |
| Ask for permission | `session/request_permission` | Forward the decision from the TUI to the pending request |
| Interrupt | `session/cancel` | Send a notification and await the prompt result |
| Manage dynamic MCPs | `_glxy/mcp` | List, connect or disconnect session-scoped MCPs on live executors |
| Executor permissions | `_glxy/executor/permissions` | Read the session inventory or set `ask` or `allow` for one live ID |
| Manage executors | `_glxy/executor/connect`, `_glxy/executor/disconnect`, `_glxy/executor/list` | Manage live connections for the required `sessionId` |
| Change an executor directory | `_glxy/executor/cd` | Validate `path` for `name` within `sessionId` and return the new `cwd` |
| Start an executor | `_glxy/executor/start` | User request with `sessionId`, `name` and `target` of `{"here":"/absolute/path"}` or `{"ssh":"user@host"}` |
| Authenticate SSH | `_glxy/ssh/prompt` | Reverse request scoped to an active SSH deployment |

Custom `_glxy/*` methods are trusted-client administration APIs, not tools
exposed to the model. Only a trusted client can invoke config, secret, provider
or session-administration methods by explicitly sending those RPCs; model tool
calls cannot reach them. ACP does not execute shell commands itself: the tool
router sends executor operations to the separate executor over its own RPC
connection.

The server checks the client’s read and write capabilities independently
before delegating mounted filesystem operations.

The TUI uses [SDK request and response types](../backend/crates/glxy-sdk/src/custom_requests.rs)
for executor operations. The [socket regression test](../tui_frontend/tui/tests/executor_requests.rs)
checks that unadvertised listing requests stay off the wire and that malformed
executor replies surface as errors while leaving the connection usable.
Each ACP connection initializes independently. The [connection handler](../backend/crates/glxy-acp/src/server/connection.rs)
keeps the negotiated filesystem and subagent capabilities together with the
client that advertised them. Session setup, child agents and replay use that
client. One client controls a live team at a time. The listener remains
available after EOF. The server reports live threads in session list metadata
as `glxy/live`. Use `session/load` after disconnect to rebind the live team,
replay history and receive child state. Explicit `session/close` releases
live resources and keeps history. The server also supports `session/delete`
and `session/fork`.

When a subagent message starts a turn on the main session, the server sends
`session_info_update` with an ACP `StateUpdate` in `_meta["glxy/mailTurn"]`.
Running precedes the first chunk and idle follows the last, including on
cancellation or error. Child turns use the state on `subagent_update`.

The server opens managed executor stdio streams directly. SSH authentication
uses an ephemeral askpass helper. Respond to `_glxy/ssh/prompt` with
`{"answer":"…"}` only for the matching `sessionId` and `destination` while
starting SSH. Render `prompt` outside chat with input echo disabled. Reject
unsolicited prompts. Disable wire logging for secrets. Model tools cannot
request managed startup.

## Remaining migration work

- [ ] Use the backend's fork handler for the TUI fork action. The TUI currently
  creates a new session and discards the source ID. Verify copied messages,
  a distinct session ID and an unchanged source conversation.
- [ ] Offer an explicit stop action using `session/close`. The backend can drop its in-memory
  session while retaining saved history. The TUI unsubscribe method is empty.
- [ ] Remove synthetic `TurnLifecycleEvent` messages. Track the prompt's
  actual request, response and failure against its own session. Check
  cancellation, switching sessions during a turn and late replies.
- [ ] Remove the dependency on UUID parsing in TUI session routing. Treat ACP
  session IDs as opaque strings.

See the [TUI backlog](../../ACP_DELEGATION_TODO.md) for missing features and
the [project overview](../../README.md#implementation-status) for executor limits.

## Protocol rules

Use the [ACP v1 initialization rules](https://agentclientprotocol.com/protocol/v1/initialization)
and SDK types directly. Follow the [extension rules](https://agentclientprotocol.com/protocol/v1/extensibility)
for project methods under `_glxy/` and additional data in `_meta`.
All project methods use `_glxy/`. Update the client, server and SDK together.

Run `just write-acp-extensions` in `glxy/` after changing a custom request.
Review the generated method list (`acp-meta.json`) and extension schema
(`acp-schema.json`) under `backend/crates/glxy-acp/`. Both are ignored by Git.
