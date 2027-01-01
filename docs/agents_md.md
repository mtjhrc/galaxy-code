# Project instructions

Place project guidance in `AGENTS.md` at the executor root. The session
server never reads project hint files from its own filesystem.

When an executor attaches, the executor reads its root `AGENTS.md` through
`fs/readProjectHints` and returns the contents to the session server. The
session server adds those contents to the agent's system prompt and refreshes
the prompt for the next inference, including when attachment happens during
an active session. Without an attached executor, no project hints are loaded.
Only the root file is read; parent directories and subdirectories are not
scanned.
