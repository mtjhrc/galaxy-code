# Exit and shutdown flow (tui)

This document describes how exit, thread cleanup, and interruption work in the
Rust TUI (`glxy/tui_frontend/tui`). The TUI uses ACP; it does not use the legacy
Codex app-server shutdown-complete event.

## Terms

- **Exit**: end the UI event loop and terminate the process.
- **Thread cleanup**: unsubscribe the active thread over ACP and abort its
  event listener.
- **Interrupt**: cancel a running operation with `Op::Interrupt`.

## Event model (AppEvent)

- `AppEvent::Exit` requests a user-initiated quit. `App` performs active-thread
  cleanup when a thread exists, then returns `AppRunControl::Exit` with
  `ExitReason::UserRequested`.
- `AppEvent::FatalExitRequest(String)` reports a fatal error or ACP stream
  disconnect. `App` exits with `ExitReason::Fatal`; this is separate from the
  user-initiated quit path.

## User-triggered quit flows

### Ctrl+C

Priority order in the UI layer:

1. Active modal/view gets the first chance to consume (`BottomPane::on_ctrl_c`).
   - If the modal handles it, the quit flow stops.
   - When a modal/popup handles Ctrl+C, the quit shortcut is cleared so dismissing
     a modal cannot accidentally prime a subsequent Ctrl+C to quit.
2. If the user has already armed Ctrl+C and the 1 second window has not expired,
   the second Ctrl+C requests exit immediately.
3. Otherwise, `ChatWidget` arms Ctrl+C and shows the quit hint
   (`ctrl + c again to quit`) for 1 second.
4. If cancellable work is active (streaming/tools/review), `ChatWidget` submits
   `Op::Interrupt`.

### Ctrl+D

- Only participates in quit when the composer is empty **and** no modal is active.
- On first press, show the quit hint (same as Ctrl+C) and start the 1 second timer.
- If pressed again while the hint is visible, request exit.
- With any modal/popup open, key events are routed to the view and Ctrl+D does not
  attempt to quit.

### Slash commands

- `/quit` and `/exit` send `AppEvent::Exit` without a confirmation prompt because
  slash commands are harder to trigger accidentally and imply clear intent to quit.

### /new

- `start_fresh_session_with_summary_hint` cleans up the current thread and
  unsubscribes tracked threads before starting a fresh ACP session.
- Starting a fresh session does not exit the UI event loop.

## Thread cleanup and disconnects

`shutdown_current_thread` uses the chat widget's current thread id to call
`thread_unsubscribe` over ACP and abort that thread's event listener. The user
exit handler invokes it when either the app or chat widget has an active thread.

An ACP event-stream disconnect is handled in `app/acp_adapter.rs`: the app records
the error and sends `AppEvent::FatalExitRequest`. It does not synthesize a
shutdown-complete protocol event or use a separate immediate-exit mode.

## Edge cases and invariants

- **Review mode** counts as cancellable work. Ctrl+C should interrupt review, not
  quit.
- **Modal open** means Ctrl+C/Ctrl+D should not quit unless the modal explicitly
  declines to handle Ctrl+C.
- User exit and fatal disconnect are distinct paths; fatal errors must not be
  hidden by fabricating a successful shutdown sequence.

## Testing expectations

At a minimum, we want coverage for:

- Ctrl+C while working interrupts, does not quit.
- Ctrl+C while idle and empty shows a quit hint, then requests exit on second press.
- Ctrl+D with modal open does not quit.
- `/quit` and `/exit` send `AppEvent::Exit` without a prompt.
- Fatal ACP disconnects use `AppEvent::FatalExitRequest`.
