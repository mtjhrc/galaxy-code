# Project instructions

Place project guidance in `AGENTS.md`. The [backend hint loader](../glxy/backend/crates/glxy/src/hints/load_hints.rs)
checks the backend config directory and the directories from the Git root
to the working directory. Outside Git it checks the working directory for
local hints. By default it looks for `.goosehints` and `AGENTS.md`. Set
`CONTEXT_FILE_NAMES` in the [backend configuration](config.md#session-server)
to change the list.

The session server currently reads hints from its own filesystem. Files
available only inside an executor may be absent from the prompt.
