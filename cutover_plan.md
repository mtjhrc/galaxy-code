
  # Hard GLXY/ACP Cutover Without Compatibility

  ## Summary

  - Treat this as an unreleased fork cleanup, not a migration. No compatibility, fallback, alias, or import path survives.
  - ACP is the only backend protocol. Remove every remaining Codex app-server/config/CLI/protocol surface.
  - codex is allowed only as backend implementation content for real upstream subscription/provider integrations. It is not allowed in frontend
    code, shared protocol/config/runtime code, non-backend docs, or any checked-in file/directory path anywhere in the product.

  ## Public Interfaces / Type Changes

  - Runtime/config surface becomes only GLXY_HOME, GLXY_SQLITE_HOME, ~/.glxy, .glxy, /etc/glxy, and .glxypolicy.
  - CLI/backend surface becomes only glxy backend --socket ...; remove app-server naming and startup aliases entirely.
  - ACP removes getConversationSummary, getAuthStatus, gitDiffToRemote, and the full fuzzyFileSearch* flow.
  - Surviving handshake types (Initialize*, ClientInfo, capabilities) move out of the v1 namespace into neutral ACP modules.
  - Frontend consumes only ACP-neutral backend metadata. It must not hardcode or directly reference Codex-specific provider/model/config/runtime
    names.

  ## Implementation Changes

  - Rename all first-party checked-in paths that contain old names:
      - glxy/app-server-client -> glxy/acp-client
      - glxy/app-server-protocol -> glxy/acp-protocol
      - glxy/backend/crates/goose/src/providers/codex.rs -> glxy/backend/crates/goose/src/providers/openai_cli.rs
      - glxy/backend/crates/goose/src/providers/chatgpt_codex.rs -> glxy/backend/crates/goose/src/providers/chatgpt_subscription.rs
      - glxy/backend/crates/goose/src/providers/codex_acp.rs -> glxy/backend/crates/goose/src/providers/chatgpt_acp.rs
      - glxy/core/tests/common/test_codex.rs -> glxy/core/tests/common/test_glxy.rs
      - glxy/tui/frames/codex -> glxy/tui/frames/glxy
      - *.codexpolicy -> *.glxypolicy
      - codex-windows-sandbox-setup.manifest -> glxy-windows-sandbox-setup.manifest
      - codex-responses-api-proxy.js -> glxy-responses-api-proxy.js
      - snapshot basenames codex_* -> galaxy_code_*
      - prompt/template/reference filenames containing codex -> neutral or glxy names
  - Remove legacy product/runtime naming everywhere outside backend provider integrations:
      - delete CODEX_HOME support
      - delete .codex and /etc/codex
      - delete appserver|app-server|app_server aliases
      - delete docs that describe Codex config locations, app-server behavior, or compatibility RPCs
  - Remove app-server compatibility logic instead of translating it:
      - replace ACP-to-legacy replay/event adapters in core/tui with ACP-native state/rendering
      - rewrite debug-client around glxy backend --socket
      - fix exec against the real ACP client surface
  - Keep any required codex strings only inside backend provider code/docs where they are the actual upstream identifiers or endpoints. Do not
    export those names through ACP, CLI arg aliases, config path handling, or frontend UI text.

  ## Test Plan

  - Regenerate ACP schema fixtures and TypeScript/JSON outputs under the renamed ACP paths.
  - Regenerate and accept snapshot renames for TUI/core after switching snapshot prefixes and frame paths.
  - Run targeted tests for touched crates, at minimum: ACP client/protocol, core, tui, cli, exec, debug-client, and any touched backend/login/
    state/sandbox/rollout crates.
  - Run just fmt, then scoped just fix -p ... for touched Rust crates.
  - Ask before the final full-workspace cargo test.
  - Acceptance searches:
      - no checked-in path anywhere under glxy/ contains codex, app-server-client, or app-server-protocol
      - outside glxy/backend/, no file content contains codex
      - outside backend provider docs/code, no file content contains app-server, CODEX_HOME, ~/.codex, .codex, /etc/codex, or the removed
        compatibility RPC names

  ## Assumptions

  - The product has not shipped, so there is no migration work and no preserved legacy behavior.
  - “Backend-only Codex mentions” means backend implementation/doc content only, never file paths and never frontend/shared/runtime/config/
    protocol surfaces.
  - If a current frontend/test/doc string mentions a Codex model/provider directly, remove or neutralize it rather than preserving it.


