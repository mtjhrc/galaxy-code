# Built-in editor files

Galaxy implements a workflow inspired by
[cled](https://github.com/mtjhrc/cled#multi-editor-flows) in the executor.
When a command opens its editor, the model gets an `editor://` path. It
edits the draft with its usual [file tools](model-tools.md#choose-the-tool-set)
and explicitly saves or aborts. No separate cled installation or PTY is
required.

By default, save or abort inside `code` with
`await call("close_editor", executor="e2", path=path, action="save")`.
Use the executor ID and path from the job. The example below shows
logical operations and uses `edit` for replacements. Models configured
for `apply_patch` can patch the same draft.

## Example

Assume a user has asked the agent to reword a commit in a checkout on
executor `e2`. IDs and results
are abbreviated. Use the exact paths returned by the tools.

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

The model can also make the first edit using an
`apply_patch(executor="e2", patch=…)` call with this payload.

```diff
*** Begin Patch
*** Update File: editor://a1/git-rebase-todo
@@
-pick 123abcd Fix routing
+reword 123abcd Fix routing
*** End Patch
```

If `shell` or `close_editor` returns `state=running`, call
`process_read(executor="e2", process="p7", wait_ms=1000)` until the next
editor opens or the command finishes. Use `list_executors()` to recover
the process ID and pending editor path after a model switch.

## File semantics

- Each invocation gets a fresh path, even if the application reuses a
  filename. The `original` field identifies the application's file on the
  executor. Use `path` for draft operations. The
  [file router](../backend/crates/glxy-acp/src/tool_router/files.rs) checks
  the exact path against the selected executor's live jobs before resolving
  disk paths. Stale and unknown references fail. Drafts never go through
  ACP filesystem mounts and are invisible to shell filesystem commands.
- A draft holds one regular UTF-8 file of up to 1 MiB without NUL bytes.
  The helper rejects a symlink as the final path component. The executor
  checks the draft revision on each update. A successful edit changes only
  the draft. Read it again to review the result before closing.
- `close_editor(action="save", …)` accepts the current draft, including an
  unchanged one. The helper checks the file's device, inode and contents
  against the original before writing in place. A conflict or write error
  leaves the draft open. Inspect the original before retrying because an
  I/O failure can leave a partial write.
- `close_editor(action="abort", …)` discards the draft and the helper exits
  with an error. The application decides what happens next. Earlier steps
  of a Git rebase may still need separate cleanup.
- Once the helper confirms a successful close, the executor expires the
  path. A lost connection during save can leave the outcome unknown.

## How the command reaches the editor

On Unix, the [executor](../backend/crates/executor/src/editor.rs) sets
`EDITOR`, `VISUAL`, `GIT_EDITOR` and `GIT_SEQUENCE_EDITOR` in the command's
environment. They point to a `glxy-editor` symlink to the running binary
in a private temporary directory. A command can override them. The
[shell tool](../backend/crates/glxy-acp/src/tool_router/editor_env.rs)
appends a warning to the result when the command text assigns one of
these variables, pointing the model back to the managed workflow.

The [helper](../backend/crates/executor/src/editor/helper.rs) accepts
one file argument and connects to the command's private Unix socket.
It keeps responsibility for the original file. The executor publishes
the pending path through process reads, and the session server uses
[`process/editor`](../backend/crates/executor-protocol/src/editor.rs)
to read, update or close the draft. The protocol carries editor state
separately from terminal output. Each command can have its own pending
editor. A shell timeout continues to run while the editor is open.
