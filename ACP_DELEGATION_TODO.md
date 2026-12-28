# TUI and session server backlog

See [ACP integration status](glxy/docs/acp-migration.md) for the methods
already in use and the remaining session lifecycle work. This list tracks
behavior that is still missing or incomplete in the running product.

## Executor access

See the [model tools and external executors guide](glxy/docs/model-tools.md)
for session routing and socket attachment details.

- [ ] Keep server-level `/connect` and `/disconnect` changes in sync with active sessions. In
  [session setup](glxy/backend/crates/glxy-acp/src/server.rs), each session
  copies the handles and mount rules. A disconnected executor can remain
  usable. Test connecting the first executor during chat, replacing a name,
  removing the default and removing the last executor in a running session.
- [x] Advertise `read`, require executor IDs on targeted model calls,
  and remove unused discovery arguments.
- [x] Allow model-requested session attachments through the server or a
  live executor. Invalidate descendants on parent loss.
- [x] Choose compact or terminal tools by provider and model, and refresh
  the tool list on model changes.
- [x] Expose interactive commands with input, output, cancellation and
  cleanup in the [job manager](glxy/backend/crates/glxy-acp/src/tool_router/jobs.rs).
- [x] Route [editor drafts](glxy/docs/editor-files.md) through file tools
  with explicit save and abort.

## Protocol cleanup

- [ ] Audit the 18 inherited `_goose/*` methods in the
  [SDK](glxy/backend/crates/glxy-sdk/src/custom_requests.rs) for callers
  outside the TUI. The TUI uses the three `_glxy/executor/*` extensions and `_glxy/mcp`.
  Check config, secret and session management callers before deleting handlers.
- [ ] Separate the UI and executor types that still depend on
  `galaxy-code-acp-protocol` from the old app-server fixtures. Keep fixtures
  while schema tests still use them.

## Prompts and commands

- [ ] Preserve supported non-text prompt content in
  [`AcpSession::send_prompt`](glxy/tui_frontend/tui/src/acp_session.rs).
  Non-text items currently become empty text. Report unsupported input to
  the user before sending the prompt.
- [ ] Handle steering, renaming, compaction, direct shell commands, background
  terminal cleanup and config reload. Their TUI methods currently return
  success without sending a request. Hide unavailable actions or show a
  clear error until each operation works. Shell execution belongs on the
  executor.
- [ ] Review and rollback already return unsupported errors in the TUI.
  Define the backend behavior before exposing these actions as working.
  There is no `/undo` or `/memory` command.
- [ ] Decide whether to expose skill browsing. The server already includes
  skill descriptions from the default executor in the system prompt. The
  TUI has no `/skills` command.

## Settings and updates

- [ ] Apply mode, config option, available command and session info changes
  in [the chat widget](glxy/tui_frontend/tui/src/chatwidget.rs). These
  `SessionUpdate` variants are currently ignored. Render file diffs from
  `ToolCallUpdate` alongside text output.
- [ ] Keep presentation settings in the TUI. Model selection already writes
  to `config.toml`. Status line, title, theme and notice persistence only
  log warnings in [the app](glxy/tui_frontend/tui/src/app.rs).
- [ ] Decide which server-owned choices to expose through ACP. Feature flags,
  personality, service tier, plan reasoning and app enablement still have
  warning-only handlers. The [collaboration picker](glxy/tui_frontend/tui/src/collaboration_modes.rs)
  builds Default and Plan locally. Model presets also assign a fixed reasoning
  level without provider capability data.
- [ ] Apply the configured [alternate screen setting](docs/tui-alternate-screen.md)
  when starting the TUI. Keep the explicit CLI override.
- [ ] Restore generation for the [config schema](glxy/backend/crates/core/config.schema.json).
  The former `write-config-schema` recipe referenced a removed executable.

## Test coverage

- [x] Check that one-time permission decisions cannot become persistent in
  the [client](glxy/backend/crates/acp-client/src/glxy.rs) and
  [provider](glxy/backend/crates/glxy/src/acp/common.rs).
- [x] Verify capability checks, typed executor replies, invalid responses
  and connection reuse in [the TUI socket test](glxy/tui_frontend/tui/tests/executor_requests.rs).
- [x] Check [session socket shutdown and path ownership](glxy/entrypoint/glxy/tests/session_socket.rs)
  and [mode and model persistence across session switches](glxy/backend/crates/glxy-acp/tests/common_tests/mod.rs).
- [x] Run the TUI suite with local session and model fixtures. Cover
  permission selection, queued input during replay and MCP credential
  masking without a running session server or a bundled model catalog.
- [ ] Add a Termlens session runner that starts the built `glxy` binary
  in a PTY with an isolated home, private sockets and a mock provider.
  Exercise startup, streaming, approval, interrupt, switching sessions,
  resume and shutdown. Check that the session and executor processes exit.
- [ ] Align the session summary's resume hint with the CLI. The formatter
  produces `glxy --resume <name>` but the entry point has no public
  `--resume` flag. Exercise the supported path through the PTY.
- [ ] Run the ignored ACP shell, filesystem and discovery cases with a
  connected executor. These tests need a real executor fixture.
