# TUI Features Pending ACP Delegation

Features that are currently stubbed, no-op, or hardcoded in the TUI and need
proper ACP backend support before they can be fully implemented.

---

## 1. Config Persistence

**Current state:** 13 `AppEvent::Persist*` variants in `app.rs` all log
`"config editing not yet implemented — edit config.toml directly"` and do
nothing.

**Affected events:**
- `PersistPersonalitySelection`
- `PersistServiceTierSelection`
- `PersistPlanModeReasoningEffort`
- `PersistModelMigrationPromptAcknowledged`
- `PersistFullAccessWarningAcknowledged`
- `PersistRateLimitSwitchPromptHidden`
- `StatusLineSetup`
- `TerminalTitleSetup`
- `SyntaxThemeSelected`
- `SetAppEnabled`

**Required:** ACP `config/write` or `config/batchWrite` endpoint on the
backend. The backend's `config/batchWrite` handler currently returns
`-32601 not supported`.

---

## 2. Skills API

**Current state:** No `/skills` slash command exists. The backend's
`skills/list` always returns an empty list. `ServerNotification::SkillsChanged`
and `EventMsg::ListSkillsResponse` / `SkillsUpdateAvailable` are silently
dropped in the TUI.

**Required:** Backend to implement skills listing and change notifications.
TUI to render skills and provide a `/skills` command.

---

## 3. Collaboration Mode / Model Presets from Backend

**Current state:** `filtered_presets()` in `collaboration_modes.rs` discards
the `available_models` parameter and returns a hardcoded 2-item list (Default,
Plan).

**Required:** Backend `model/list` to return real model presets with mode
information. TUI to use the response to populate collaboration modes
dynamically.

---

## 4. `AccountLoginCompleted` Notification

**Current state:** Silently dropped in `chatwidget.rs` (no-op arm).

**Required:** Could trigger a UI refresh (re-fetch account state, update auth
indicators). Low priority.

---

## 5. Silently Ignored Server Notifications

The following `ServerNotification` variants arrive from the backend but are
silently discarded in the TUI with `=> {}`:

- `ThreadStarted` — could update thread list / tab bar
- `ThreadStatusChanged` — could show thread status indicator
- `ThreadArchived` / `ThreadUnarchived` — could update resume picker
- `RawResponseItemCompleted` — raw response passthrough
- `CommandExecOutputDelta` — could show live command output
- `McpToolCallProgress` — could show MCP tool progress
- `McpServerOauthLoginCompleted` — could update MCP auth status
- `AppListUpdated` — could refresh app/plugin list
- `FsChanged` — could show filesystem change indicators
- `ContextCompacted` — could show compaction notification

Each of these may need TUI rendering logic once the feature matures.

---

## 6. Thread Rollback / Undo

**Current state:** `/undo` slash command was removed (was commented out).
`on_undo_started`/`on_undo_completed` handlers exist and are now available in
production. Backend `thread/rollback` returns `-32601 not supported`.

**Required:** Backend to implement `thread/rollback`. TUI to re-add `/undo`
slash command wired to the ACP endpoint.

---

## 7. Feature Flags from Backend

**Current state:** `update_feature_flags()` in `app.rs` receives feature flag
updates but only logs a warning and does not persist.

**Required:** Backend to provide feature flag state via ACP. TUI to apply
flags from backend rather than local config.

---

## 8. Dynamic Tool Calls

**Current state:** `ServerRequest::DynamicToolCall` is auto-rejected with
"Dynamic tool calls are not supported." in `acp_requests.rs`.

**Required:** If dynamic tool execution in the TUI is desired in the future,
this needs a proper handler. Currently the rejection is correct since the TUI
should not execute tools (per GOAL.md).

---

## 9. Memory Management

**Current state:** `/memory drop` and `/memory update` slash commands were
removed (were stubs). No ACP endpoints exist for memory operations.

**Required:** Backend memory management API (`memory/drop`, `memory/update`
or similar). TUI to re-add slash commands wired to ACP.
