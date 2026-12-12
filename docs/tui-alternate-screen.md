# TUI scrollback

The [TUI launcher](../glxy/tui_frontend/tui/src/lib.rs) uses the terminal's
alternate screen for a full-screen interface. It switches to inline mode in
Zellij to preserve scrollback.

For inline mode in any terminal, pass `--no-alt-screen` when connecting to
the [session server](getting-started.md#start-the-servers).

```sh
./target/debug/glxy --glxy-socket "$PWD/.glxy/session.sock" --no-alt-screen
```

The [config loader](../glxy/backend/crates/core/src/config/mod.rs) reads the
top-level `tui_alternate_screen` key, but startup currently passes `Auto` to
`determine_alt_screen_mode`. Use the command-line option for now.
