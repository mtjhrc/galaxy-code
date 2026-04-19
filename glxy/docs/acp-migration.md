# ACP Migration: Banned Types → Standard ACP

The acp-client shim (`acp-client/src/goose.rs`) intercepts requests from the
TUI and handles them locally or translates them before forwarding to the
backend.  **This is wrong.**  All communication between the TUI and backend
MUST use the standard ACP protocol directly.

Reference: <https://agentclientprotocol.com/protocol/overview>

## Old (BANNED) methods → Standard ACP replacement

| Old method (banned)                    | ACP standard replacement       | Status     | Notes |
|----------------------------------------|--------------------------------|------------|-------|
| `thread/list`                          | `session/list`                 | **DONE**   | Picker now sends `ListSessionsRequest` to backend |
| `thread/start`                         | `session/new`                  | TODO       | Backend already handles `session/new` |
| `thread/resume`                        | `session/load`                 | TODO       | Backend already handles `session/load` |
| `thread/fork`                          | `session/fork`                 | TODO       | Backend already handles `session/fork` (unstable) |
| `thread/read`                          | `session/load` (replay)        | TODO       | ACP replays history via `session/update` notifications |
| `turn/start`                           | `session/prompt`               | TODO       | Backend already handles `session/prompt` |
| `turn/interrupt`                       | `session/cancel`               | TODO       | Backend already handles `session/cancel` (notification) |
| `turn/steer`                           | `session/prompt` (continuation)| TODO       | May need ACP extension |
| `thread/name/set`                      | `session/update` notification  | TODO       | Use `session_info_update` |
| `thread/unsubscribe`                   | `session/close`                | TODO       | Backend already handles `session/close` (unstable) |
| `thread/loaded/list`                   | Remove entirely                | TODO       | Was an in-memory shim concept; not needed with proper ACP |
| `thread/compact/start`                 | ACP extension (`_glxy/...`)    | TODO       | No ACP standard equivalent |
| `thread/rollback`                      | ACP extension (`_glxy/...`)    | TODO       | No ACP standard equivalent |
| `thread/shellCommand`                  | ACP extension (`_glxy/...`)    | TODO       | No ACP standard equivalent |
| `thread/backgroundTerminals/clean`     | ACP extension (`_glxy/...`)    | TODO       | No ACP standard equivalent |
| `thread/requestPermission`             | `session/request_permission`   | TODO       | Already wired via SACP permission callbacks |
| `model/list`                           | ACP extension or init caps     | TODO       | Models exposed via session config options |
| `skills/list`                          | ACP extension (`_glxy/...`)    | TODO       | No ACP standard equivalent |
| `config/batchWrite`                    | ACP extension (`_glxy/...`)    | TODO       | No ACP standard equivalent |

## Old (BANNED) types → Standard ACP types

| Old type (banned)                | ACP standard replacement      | Notes |
|----------------------------------|-------------------------------|-------|
| `Thread` (v2.rs)                 | `SessionInfo`                 | ACP `session/list` returns `SessionInfo` |
| `ThreadListResponse`             | `SessionListResponse`         | Wraps `Vec<SessionInfo>` |
| `ThreadListParams`               | `ListSessionsRequest`         | Standard ACP params: `cwd`, `cursor` |
| `ThreadStartResponse`            | `NewSessionResponse`          | `session/new` response |
| `ThreadResumeResponse`           | (none - use `session/load`)   | `session/load` replays via notifications |
| `ThreadForkResponse`             | `ForkSessionResponse`         | `session/fork` response |
| `Turn`                           | Content via `session/update`  | ACP streams content as notifications |
| `TurnStartResponse`              | `PromptResponse`              | `session/prompt` response |
| `TurnInterruptResponse`          | (none - cancel is notification)| `session/cancel` has no response |
| `ThreadItem`                     | `SessionInfo`                 | Used for rollout listing |
| `ThreadId`                       | `SessionId` (string)          | Standard ACP session identifier |

## Rules

1. **NEVER** introduce shims, stubs, or compatibility layers between
   internal components.  Use the ACP types directly.
2. **NEVER** handle backwards compatibility for old protocols that no
   longer exist.
3. Custom methods that have no ACP standard equivalent MUST use the
   `_glxy/` prefix (ACP extensibility convention: underscore-prefixed
   methods).
4. Extra data beyond what ACP standard provides goes into `_meta`
   fields (ACP extensibility convention).
5. The backend (goose-acp) speaks SACP natively.  The TUI should send
   SACP requests and receive SACP responses — no translation layer in
   between.
