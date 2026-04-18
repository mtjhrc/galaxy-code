# TUI Frontend Legacy Cleanup Plan

## 1. Delete legacy protocol variants (safe, no behavior change)

**Protocol crate (`acp-protocol`):**
- Remove `ApplyPatchApproval` and `ExecCommandApproval` from the `ServerRequest` enum in `common.rs:782-794`
- Delete `ApplyPatchApprovalParams`, `ApplyPatchApprovalResponse`, `ExecCommandApprovalParams`, `ExecCommandApprovalResponse` from `v1.rs:54-91`
- Remove their re-exports from `acp-protocol/src/lib.rs:20-25`
- Delete the serialization test in `common.rs:1024-1064` that constructs them

**TUI (`tui/`):**
- Remove the 2 stub match arms in `acp_requests.rs:91-99`
- Remove the 2 match arms in `acp_adapter.rs:366-368`
- Remove the 2 match arms in `chatwidget.rs:6263-6270`

**Exec crate (`exec/`):**
- Remove the 2 rejection match arms in `exec/src/lib.rs:1374-1396`

## 2. Delete the announcement tip fetcher + promotional tooltips

**`tooltips.rs`:** Gut the entire module. Remove:
- The `announcement` submodule (lines 120-261) — removes the HTTP fetch to `openai/codex`
- All promotional tooltip constants (`PAID_TOOLTIP`, `FREE_GO_TOOLTIP`, etc., lines 12-18)
- The plan-based promo logic in `get_tooltip` (lines 60-82) and `pick_paid_tooltip` (lines 102-108)
- All tests related to announcements and paid tooltips

**Keep:** The random `tooltips.txt`-based tips (`pick_tooltip`, `RAW_TOOLTIPS`, `ALL_TOOLTIPS`).

**`lib.rs:718`:** Remove `tooltips::announcement::prewarm()` call.

**`history_cell.rs:1199-1202`:** Simplify `get_tooltip` call (remove `plan` parameter since promo logic is gone).

**`Cargo.toml`:** Remove `reqwest` dependency (only used by the fetcher). Also remove `chrono`, `toml`, `regex-lite` if they're only used by the announcement module (need to verify).

## 3. Delete Windows sandbox code from TUI

**`app.rs`:** Remove all `BeginWindowsSandbox*` / `EnableWindowsSandbox*` event handlers (lines 4537-4715), `spawn_world_writable_scan` (line 5938), and related setup logic.

**`app_event.rs`:** Remove 5 Windows sandbox `AppEvent` variants (lines 370-399).

**`chatwidget.rs:8800`:** Remove `apply_world_writable_scan_and_denies` call.

**`chatwidget.rs`:** Remove Windows sandbox NUX / setup code referencing `ELEVATED_SANDBOX_NUX_ENABLED`, `sandbox_setup_is_complete`.

**`lib.rs`:** Remove `WindowsSandboxLevelExt` import (line 37), `should_prompt_windows_sandbox_nux_at_startup` (line 998), `config.set_windows_sandbox_enabled` calls (lines 1379, 1395).

**`Cargo.toml:106`:** Remove `galaxy-code-windows-sandbox` dependency.

## 4. Fix hardcoded model names (CRITICAL)

**`chatwidget.rs:8313-8315`:** Remove the hardcoded model name check. Replace with model-agnostic approach — use `warn_effort` alone. Delete `warn_for_model` variable and update `show_warning` at line 8399.

**`title_setup.rs:83`:** Replace `"gpt-5.2-codex"` with a generic placeholder like `"model-name"`.

## 5. Remove history.jsonl support from TUI

**`app.rs:2171-2228`:** Delete `try_handle_local_history_op` entirely and its caller at line 1871.

**`acp_session.rs:1136`:** Remove `message_history::history_metadata(config)` call.

**`chatwidget.rs:5797`:** Remove `Op::AddToHistory` submission.

**`chatwidget.rs:6925`:** Remove `EventMsg::GetHistoryEntryResponse` handler.

**`chatwidget.rs:3912`:** Remove `handle_history_entry_response` method.

**`bottom_pane/chat_composer_history.rs`:** Remove `Op::GetHistoryEntryRequest` issuance. Simplify to in-session only history (no cross-session persistence).

**`app_event.rs`:** Remove `HistoryEntryResponse` variant from `AppEvent`.

**`app.rs`:** Remove `use galaxy_code_core::message_history`.

## 6. Remove TUI direct SQLite access

**`lib.rs:673-675`:** Remove `log_db` layer setup.

**`lib.rs:1055-1103`:** Remove `read_session_cwd` and `read_session_model` functions.

**`lib.rs:48`:** Remove `use galaxy_code_rollout::state_db::get_state_db`.

## 7. Remove direct rollout file reading

**`resume_picker.rs`:** Remove `spawn_rollout_page_loader` (dead code, line 316-340) and its caller `run_session_picker` (also dead code, line 222-240).

**`Cargo.toml`:** Remove `galaxy-code-rollout` dependency if no longer needed. Evaluate if `galaxy-code-state` can be removed.

## 8. Remove hardcoded OpenAI/Codex URLs

- `feedback_view.rs:30` — Replace `openai/codex` GitHub URL or remove
- `chatwidget.rs:9033,9078,9143` — Remove `developers.openai.com/codex/windows` URLs
- `history_cell.rs:1804` — Remove `developers.openai.com/codex/mcp` URL
- `clipboard_paste.rs:261` — Remove comment referencing `openai/codex` PR

## 9. Remove linux sandbox exe path from TUI config

**`lib.rs:550`:** Remove `galaxy_code_linux_sandbox_exe` from `ConfigOverrides`.

## 10. Naming cleanup (lower priority)

- Rename `AppServerRequestId` -> `AcpRequestId`
- Rename `McpLegacyRequestKey` -> `McpRequestKey`
- Replace `app-server` in comments/variable names
- Rename `CodexVersion` -> `GlxyVersion` in `status_line_setup.rs`
- Replace `"codex"` -> `"glxy"` in `title_setup.rs:77`
