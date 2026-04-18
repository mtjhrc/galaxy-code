# Command Execution Approval Flow (Backend <-> Frontend)

This document traces the current end-to-end flow for a command/tool call that needs user approval.

## Scope

This is the path used by the current `glxy backend` entrypoint (`goose_acp::server::run_socket(...)`) and TUI ACP client wiring.

## Short Answer

Yes, command/tool approval is requested from the frontend, but command execution itself happens in the backend.

The backend asks for approval, waits, receives the decision, then executes (or denies) the tool call in backend code.

## Full Sequence

1. The model emits tool calls in a turn.
   - Backend agent loop classifies tool requests and permission-inspects them:
   - `glxy/backend/crates/goose/src/agents/agent.rs` (tool inspection and `needs_approval` split around lines 1415-1469).

2. For each tool call that needs approval, backend emits an action-required message and waits.
   - `Agent::handle_approval_tool_requests(...)`:
   - `glxy/backend/crates/goose/src/agents/tool_execution.rs` lines 82-166.
   - It registers a confirmation receiver (`tool_confirmation_router.register(...)`), emits `.with_action_required(...)`, then awaits the decision.

3. Goose ACP server turns that action-required event into a permission request over the socket.
   - Detects `ActionRequiredData::ToolConfirmation`:
   - `glxy/backend/crates/goose-acp/src/server.rs` lines 1036-1051.
   - Builds and sends `RequestPermissionRequest` to connected client:
   - `glxy/backend/crates/goose-acp/src/server.rs` lines 1234-1281.

4. ACP client shim (used by TUI) receives that permission request and emits a TUI event.
   - Receives `RequestPermissionRequest` and stores pending responder:
   - `glxy/backend/crates/acp-client/src/goose.rs` lines 1209-1245.
   - Emits `AcpEvent::PermissionRequest(GooseAcpPermissionRequest { ... })`.

5. TUI converts that event into an approval modal request.
   - `handle_acp_permission_request(...)` builds `ApprovalRequest::Exec`:
   - `glxy/tui_frontend/tui/src/app/acp_adapter.rs` lines 250-275.
   - Approval overlay renders options and handles selection:
   - `glxy/tui_frontend/tui/src/bottom_pane/approval_overlay.rs` lines 211-267.

6. User chooses approve/deny/cancel in TUI.
   - TUI emits an `ExecApproval` app command:
   - `glxy/tui_frontend/tui/src/bottom_pane/approval_overlay.rs` lines 252-267.
   - App resolves the pending permission request via ACP:
   - `glxy/tui_frontend/tui/src/app.rs` lines 2434-2440.
   - `glxy/tui_frontend/tui/src/acp_session.rs` lines 788-795.

7. ACP client shim maps the TUI decision back to goose permission response.
   - `resolve_permission_request(...)` command path:
   - `glxy/backend/crates/acp-client/src/goose.rs` lines 1413-1430.
   - Pending permission is resolved and response sent:
   - `glxy/backend/crates/acp-client/src/goose.rs` lines 669-688.

8. Goose ACP server receives that response and forwards confirmation to agent.
   - On request result, calls `agent.handle_confirmation(...)`:
   - `glxy/backend/crates/goose-acp/src/server.rs` lines 1280-1289.

9. Backend agent unblocks the waiting approval and decides execution path.
   - Confirmation routing:
   - `glxy/backend/crates/goose/src/agents/agent.rs` lines 974-993.
   - Waiting approval flow consumes confirmation:
   - `glxy/backend/crates/goose/src/agents/tool_execution.rs` lines 116-162.
   - If approved, backend dispatches tool call.
   - If denied/cancelled, backend records declined tool response.

10. Backend executes the tool call (not frontend).
   - Dispatch is in backend:
   - `glxy/backend/crates/goose/src/agents/agent.rs` lines 618-625.
   - Actual tool execution goes through `extension_manager.dispatch_tool_call(...)`.

11. Tool output and completion are streamed back to frontend.
   - Backend emits tool updates:
   - `glxy/backend/crates/goose-acp/src/server.rs` lines 1188-1228.
   - ACP client maps updates to TUI-facing notifications:
   - `glxy/backend/crates/acp-client/src/goose.rs` lines 530-640.
   - Turn completion is sent:
   - `glxy/backend/crates/acp-client/src/goose.rs` lines 1049-1057.

## Notes

- In this active path, approvals travel as goose `RequestPermissionRequest`/`RequestPermissionResponse` over the ACP transport shim.
- The TUI may label these as exec approvals, but the approval transport itself is permission-request based in this backend path.
- Frontend does not run the approved command; backend runs it after approval.

## Sandboxing In This Flow

### Does backend execute approved commands in a sandbox here?

For the current ACP/goose path documented above: not by the `galaxy-code-core` sandbox manager.

- Backend entrypoint starts goose ACP server:
  - `glxy/entrypoint/glxy/src/main.rs` line 82 (`goose_acp::server::run_socket(...)`).
- Approved command-like tool calls in goose developer shell are executed with direct process spawn:
  - `glxy/backend/crates/goose/src/agents/platform_extensions/developer/shell.rs` lines 394-408 (`run_command` -> `.spawn()`).
  - `glxy/backend/crates/goose/src/agents/platform_extensions/developer/shell.rs` lines 485-553 (`build_shell_command`, `tokio::process::Command::new(...)`).

So in this path, enforcement is approval-driven, not `linux-sandbox`/bubblewrap-driven. It may still run inside an external sandbox if the entire backend process itself is launched inside one (for example Flatpak/container), but this flow does not wrap each command with `galaxy-code-linux-sandbox`.

### Removed stacks and hooks (current state)

The following stacks/hooks are removed from this fork and are not used:

- `backend/crates/apply-patch` crate and apply-patch interception/handler wiring in `galaxy-code-core`.
- `backend/crates/shell-escalation` crate (`galaxy-code-execve-wrapper` path).
- `backend/crates/linux-sandbox` and vendored bubblewrap sources.

`shell_command` zsh-fork escalation is now a no-op fallback path and does not spawn an execve wrapper.
