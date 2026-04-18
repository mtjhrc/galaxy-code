# GLXY Cutover Plan (Implemented Baseline)

## Goals

- Enforce a hard split between frontend and backend surfaces.
- Keep a single multiplexed `glxy` binary.
- Make TUI the only frontend runtime.
- Aggressively delete legacy cloud-task/frontend-adjacent crates.

## New Topology

Under `glxy/`:

- `entrypoint/`:
  - `entrypoint/glxy` contains the single `glxy` binary crate.
- `tui_frontend/`:
  - `tui_frontend/tui` contains the TUI crate.
- `backend/`:
  - backend/server/vendor-goose crates and backend docs.
- `utils/`:
  - shared utility crates.

## Hard Deletions

Removed crates/directories:

- `glxy/cloud-tasks`
- `glxy/cloud-tasks-client`
- `glxy/cloud-tasks-mock-client`
- `glxy/cloud-requirements`
- `glxy/debug-client`

No compatibility layer, shim, or fallback behavior was added.

## Command Surface

Single binary remains:

- `glxy` (interactive TUI)
- `glxy backend --socket <PATH>`
- `glxy setup` (temporary; slated for rename/removal in a later pass)

## Workspace/Build Changes

- Workspace members updated to new paths:
  - `entrypoint/glxy`
  - `tui_frontend/tui`
- Removed cloud-task crate members and workspace dependency entries.
- Updated internal path dependencies for moved entrypoint crate.

## Next Pass (Intentional Follow-up)

- Continue removing legacy `app-server` naming from comments/docs/help text where not protocol-critical.
- Decide final replacement for temporary `glxy setup` naming.
- Consider further backend-side crate consolidation under `backend/` for non-frontend, non-utils crates still at root.
