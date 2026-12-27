# Built-in editor files

Proposed extension to the [model tools](model-tools.md). Follow
[cled's interactive workflow](https://github.com/mtjhrc/cled#multi-editor-flows).
The executor already owns the child process, so it can also host the editor
rendezvous. The model runs a normal command, edits a virtual text file with
its usual tools, then explicitly finishes the editor invocation.

## Example

Assume a user has asked the agent to reword a commit in a checkout on
executor `e2`. These are illustrative tool calls and results.

```text
shell(executor="e2", command="git rebase -i HEAD~2")
  state=waiting_for_editor  process=p7  path=editor://a1/git-rebase-todo

read(executor="e2", path="editor://a1/git-rebase-todo")
  pick 123abcd Fix routing
  pick 456def0 Add tests

edit(executor="e2", path="editor://a1/git-rebase-todo",
     before="pick 123abcd", after="reword 123abcd")
close_editor(executor="e2", path="editor://a1/git-rebase-todo", action="save")
  state=waiting_for_editor  process=p7  path=editor://a2/COMMIT_EDITMSG

read(executor="e2", path="editor://a2/COMMIT_EDITMSG")
  Fix routing

write(executor="e2", path="editor://a2/COMMIT_EDITMSG",
      content="Route file reads to the selected executor\n")
close_editor(executor="e2", path="editor://a2/COMMIT_EDITMSG", action="save")
  state=exited  process=p7  exit_code=0
```

A model using the patch profile can make the first edit through its normal
`apply_patch(executor="e2", patch=…)` call with this payload.

```diff
*** Begin Patch
*** Update File: editor://a1/git-rebase-todo
@@
-pick 123abcd Fix routing
+reword 123abcd Fix routing
*** End Patch
```

Each editor invocation gets a fresh opaque ID, even when Git reuses a filename.
Parallel commands on one executor can each wait on their own buffer. Include
pending editor paths and process IDs in session inventory after compaction or
a model switch. Never infer the target from a global "current editor".

## File semantics

- Recognize `editor://<id>/<label>` in a shared file target parser **before**
  [working-directory resolution](../backend/crates/glxy-acp/src/tool_router/mod.rs)
  and patch path normalization. Parse to either a disk path or an editor
  reference. Check the exact issued reference against the calling session,
  executor connection and live process. The label is display text only.
  Reject unknown or stale references without falling through to disk.
- Implement the editor target as an executor-owned, bounded UTF-8 draft.
  Reuse line slicing, unique replacement, patch application, diff previews
  and approvals. Serialize mutations and reject stale read-modify-write
  operations using a draft revision. First support single-buffer update
  patches. Reject mixed targets, creation, deletion and rename before
  applying any hunk. Never send virtual paths to ACP filesystem mounts.
- A write changes the draft and keeps the editor open for further edits.
  `close_editor(action="save")` accepts the current draft, including an
  unchanged one. Check the original file for concurrent changes and surface
  conflicts or write failures with the draft still open. On successful
  write-back the helper exits zero. `action="abort"` discards the draft and
  exits nonzero. The invoking application decides what happens next.
  Aborting an editor does not roll back earlier steps of a rebase.
- The namespace exists in Galaxy's file tools. Shell programs continue to
  see ordinary OS files. No FUSE mount or temporary path on the session host
  is needed. Avoid a general virtual filesystem until another use case needs it.

## Execution and delivery

1. For agent shell runs with editor support, the executor sets `EDITOR`,
   `VISUAL`, `GIT_EDITOR` and `GIT_SEQUENCE_EDITOR` to an executable entry
   point in the [glxy binary](../entrypoint/glxy/src/main.rs). Use a path
   that also works for programs that directly execute the variable as a
   filename. Keep this environment local to the child. Explicit overrides
   by the command still work.
2. The helper opens the application's file on that machine and waits on a
   private per-process channel to the executor. Exchange the initial content
   and display name, then the accepted content or abort decision. The helper
   retains responsibility for writing the original and acknowledging the
   outcome. Never accept a destination path from the model at close time.
   Treat requests from child programs as untrusted. Enforce file permissions
   on the underlying target and show it in approval previews. Limit v1 to
   one regular text file per invocation. Fail unsupported invocations visibly.
3. Extend the [executor protocol](../backend/crates/executor-protocol/src/protocol.rs)
   with pending editor state on process reads and operations to read, update
   and finish drafts. Retain the pending state until acknowledged so an
   editor opening before the first poll cannot be missed. Never parse
   terminal output for control messages.
4. Change the [shell polling loop](../backend/crates/glxy-acp/src/tool_router/backend.rs)
   to return immediately on editor wait and retain the process registration.
   Both `shell` and `process_read` can observe a pending editor. Finishing
   waits for the next editor, actual exit, or a bounded yield with a process
   handle. Preserve output cursors. Keep `process_read` available for yielded
   commands in either profile. An editor wait requires no PTY.
5. Offer `close_editor` while an editor is pending. Reuse the same catalog
   refresh as executor attachment. Enable the editor environment only when
   the profile can read, modify, close and resume the file workflow. Keep
   abort and process cancellation available if permissions change. On hard
   timeout, cancellation or executor disconnect, wake blocked helpers with
   failure, invalidate drafts and clean up managed processes. Report unknown
   outcomes if the connection drops during save.

## First integration tests

Use a real executor and a child that invokes its editor twice on the same
filename. Assert that the first save reaches the child, the old ID expires,
and aborting the second invocation preserves the first save. Exercise the
same flow with replacement and patch profiles. Then test a real interactive
Git rebase in a temporary repository following
[cled's multi-editor test](https://github.com/mtjhrc/cled/blob/main/test-multi-editor.sh).

Cover early open, unchanged save, failed write-back, concurrent modification,
parallel editors, cross-session access, malformed patch targets, process
cancellation and connection loss. Verify that neither the TUI filesystem
nor another executor receives any editor file operation.
