# Model tools and attaching external executors

[Session attachments](../../docs/config.md#session-attachments) support direct
and relayed Unix connections. The examples omit extension prefixes and
shorten session-generated IDs for readability.

**The agent uses its existing shell to build the environment.** It can
run Podman, boot QEMU or invoke a launcher built with libkrun. The only
Galaxy-specific step is attaching a Unix stream socket that speaks the
executor protocol. There is no sandbox API to implement.

## Keep the prompt prefix stable

For a fixed model, role and configuration, keep the system prompt and
ordered tool definitions identical across executor connections, disconnects
and editor changes. Both [OpenAI](https://developers.openai.com/api/docs/guides/prompt-caching)
and [Anthropic](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)
place tool definitions before conversation history. Changing a schema or
inserting live state into the system prompt can prevent reuse of the
cached history that follows it.

Use `list_executors` for current IDs, working directories and processes.
An empty list means no executor is connected. The user must attach the
first one. Dispatch checks live resources and permissions on each call.
For example, `transfer` needs two distinct executors and `close_editor`
needs a pending draft. Keep dynamic MCP tools behind deferred discovery.
A model switch or a change to a directly advertised MCP schema can still
change the prefix.

## Example with rootless Podman

Assume executor `e1` runs on a remote workstation. Only that workstation
can see the container socket. The agent has permission to run Podman.
For this example, a local image contains `glxy` on PATH and a checkout
with its offline dependencies at `/work`. These are example prerequisites,
not an image supplied by Galaxy.

The agent runs this script through **`shell(executor="e1", …)`**. A
[Podman bind mount](https://docs.podman.io/en/latest/markdown/podman-run.1.html)
exposes just a fresh directory for the executor listener. The guest has
no access to the Galaxy session control socket.

```sh
set -eu
dir=$(mktemp -d "${XDG_RUNTIME_DIR:?}/glxy.XXXXXXXX")
cid=$(podman run --detach --rm --pull=never --network=none --user=0 \
    --volume "$dir:/run/attach:Z" --entrypoint glxy localhost/rust-test \
    executor --listen unix:///run/attach/exec.sock)
printf 'container=%s uri=unix://%s/exec.sock\n' "$cid" "$dir"
```

The agent keeps the returned container ID for cleanup. Detached startup
can finish before the listener is ready. Wait for the socket on `e1` with
a bounded timeout, then let Galaxy verify the handshake. Illustrative calls
using the returned values follow.

```text
connect_executor(via="e1", name="linux", uri="unix:///run/user/1000/glxy.Ab12Cd34/exec.sock", root="/work")
  executor="e2"  via="e1"  name="linux"  root="/work"  detachable=true

shell(executor="e2", command="cargo test --offline")
read(executor="e1", path="Cargo.toml")

disconnect_executor(executor="e2")
shell(executor="e1", command="podman stop <returned-container-id>")
```

Use the original host shell for cleanup even if attachment fails. After
the container exits, remove any leftover socket and the temporary directory.
A fresh image checkout does not contain uncommitted changes from `e1`.

## Required routing through `via`

Only users can attach or start executors on the session server. Those
routes appear with `via="server"` in the inventory. For `connect_executor`,
pass a live executor ID as `via`. That executor opens the socket.
Missing, stale, unauthorized or
unsupported routes fail before dialing. Never try the same path on another
host. The `uri` belongs to the dialer and `root` belongs to the new child.

```text
session server
  └── e1  remote workstation                via="server"
       └── e2  Podman container             via="e1"
            └── e3  guest behind a relay    via="e2"
```

If a guest relay is listening inside the container, attach another level.

```text
connect_executor(via="e2", name="guest", uri="unix:///run/guest.sock", root="/src")
  executor="e3"  via="e2"  name="guest"  root="/src"  detachable=true
read(executor="e3", path="Cargo.toml")
```

Subsequent calls address the child directly by ID. The session server
retains the route. Neither the model nor the TUI repeats the chain.

For QEMU or a libkrun-based launcher, the agent arranges guest startup
and a stream relay using the facilities available on that host. For
example, forward a host Unix socket over a persistent connection to the
guest's executor listener. Sharing a directory across a VM boundary alone
does not establish a stream between kernels. The same Galaxy call works
once the relay is listening.

### Transport and lifetime

1. Authorize the exact route and pin the parent's live connection. For
   `server`, open the Unix stream locally. Otherwise require relay support
   on the selected parent and request a Unix stream on that connection.
   The parent opens the socket with its own OS permissions.
2. The [executor/relay RPC](../backend/crates/executor-protocol/src/relay.rs)
   supports open, read, write and close. Stream IDs are scoped to one
   connection. Each stream has at most one outstanding 32 KiB chunk in
   each direction. A stalled read leaves sibling streams usable. A relay
   has access to child traffic, so only approve trusted routes.
3. Feed either stream into [JsonRpcConnection::from_stream](../backend/crates/executor-protocol/src/connection.rs).
   The session server runs the ordinary executor handshake end to end.
   Recheck the parent before registering the new child. Close the stream
   if initialization fails or the parent was revoked during attachment.
4. Save an immutable parent ID with each new attachment. A fresh ID can
   have only an existing parent. Allow up to eight relay hops, 32 streams
   per connection and 64 targets when attaching to a session.
   Disconnecting `e2` revokes `e2` and `e3` together, leaving `e1` and its
   other children usable. The disconnect result lists all affected IDs.
   Parent loss invalidates the route, including for calls still awaiting
   approval. A lost connection can leave the outcome of a command unknown.

## Dynamic MCP servers

Use `await call("list_mcp")` in Python to find live executor IDs and dynamic
attachments. The model and [slash commands](../../docs/config.md#connecting-to-mcp-servers)
share these attachments. Connecting requires a live executor. The
[executor permission](../../docs/config.md#executor-permissions) controls
approval for model attachments and tool calls.

```python
machine = await get_executor("e2")
demo = await machine.attach_mcp("demo", ["python3", "echo_mcp.py"], workdir="/work")
await demo.echo(text="hello")
await demo.detach()
```

The example assumes a server that provides an `echo` tool. For a service
already listening on the executor, use a Streamable HTTP endpoint instead.

```python
browser = await machine.attach_mcp("browser", url="http://localhost:8931/mcp")
```

The executor starts the process or opens the HTTP(S) connection. The
session server negotiates MCP over a relayed stream and indexes the tools
on attachment. This interface
does not forward session credentials or support interactive OAuth.

When an MCP server sends `notifications/tools/list_changed`, Galaxy refreshes
its tools without reconnecting. Changes to direct tools reach the next model
request. Deferred tools refresh on lookup and stay out of the provider's
tool definitions. If an executor MCP refresh fails, Galaxy hides that
attachment's stale tools and retries on the next lookup. Servers that change
their tools silently still require a reconnect.

`connect_mcp` and `disconnect_mcp` stay in the catalog even when no
executor is connected. A disconnect, transport failure or loss of the executor route
removes its MCP tools from discovery and dispatch.

### Deferred discovery

Use the same Python methods for configured servers (direct or deferred)
and executor attachments. Configured servers work without an executor.

```python
inventory = await call("list_mcp")
print(inventory["configured"], inventory["attachments"])
docs = await get_mcp("docs")
await docs.lookup(query="setup")
demo = await get_mcp("demo")
await demo.echo(text="hello")
```

Use the server key from `configured` or the attachment's `name`.
An attachment named `demo` is rejected if a configured server already
uses `demo` or the tool namespace `mcp_demo`. Only attachments support
`detach()`. Reopen a handle with `get_mcp` to discover changed methods.

The lower-level wrappers `search_tools` and `call_tool` default to
code-only access. You can [enable direct calls](../../docs/config.md#executor-tool-selection).
The wrappers cover all dynamic MCPs and [static servers configured for deferred
discovery](../../docs/config.md#connecting-to-mcp-servers). Attaching or
detaching an MCP leaves the provider's tool definitions and system prompt
unchanged. Discovery results enter conversation history as tool responses.

- `search_tools(query, offset=0)` matches all whitespace-separated terms
  against names and descriptions, ignoring case. An empty query matches
  everything. Results include up to ten tools with their input schemas
  and server instructions. Pass `next_offset` as `offset` for another page
  until it is null.
- `call_tool(name, arguments)` takes the exact returned name and a JSON
  object. Galaxy checks the live catalog, then inspects and authorizes the
  actual action with its arguments. A stale result cannot authorize a call.
  Direct tools retain their own calling convention.

## Python tool calls with Monty

Start a fresh [Monty](https://github.com/pydantic/monty) Python script
with `code(code="...")`. The session server runs it in a worker and
returns printed output and the final expression. Top-level `await` works
without an event loop setup. Arithmetic needs no executor.

```python
import math
sum(math.sqrt(x) for x in [9, 16, 25])
```

### Background scripts and timers

Start with `code(code="...", background=true)` to return a task ID
immediately. A foreground script also moves to the background on its
first bare `yield_to_model(data)`. The model receives the notification
and task ID in the tool result. The script keeps running without waiting
for a reply. Use `await yield_to_model(data)` when the script needs
a decision before continuing.

For example, on a machine with a build status command, this script
polls up to ten times and asks before retrying a failed build.

```python
import asyncio

machine = await get_executor("machine1")
yield_to_model("Monitoring the build")
for attempt in range(10):
    status = await machine.shell("build-status")
    state = status["output"].strip()
    if state == "failed":
        if await yield_to_model({"retry": True, "attempt": attempt + 1}):
            await machine.shell("retry-build")
        else:
            break
    elif state == "passed":
        break
    await asyncio.sleep(30)
state
```

Timers suspend the worker without calling the model. The session server
allows up to one hour per sleep. Use `asyncio.sleep` with `await`.
Blocking `time.sleep` and direct OS access remain disabled.

Notifications, questions, failures and completion wake an idle agent.
During a turn they queue in order for delivery after the turn ends.
A notification reports `running`, a question reports `yielded` with a
single-use resume ID, and a final result reports `completed` or `failed`.
To resume in the background, pass `background=true` again with `resume`
and `value`. A saved awaitable can be awaited later. If the notification
has already gone out, awaiting it sends a question with the same data.

Up to four background scripts can run per agent. Use
`code(cancel="<task-id>")` to stop one. Cancelling the session's current
work stops its active monitors. Unloading the session or restarting the
server ends background scripts. Already issued commands may have effects
on their executor.

### Yield to the model

`await yield_to_model(data)` pauses the script and returns JSON to the
model. It can decide what to send back immediately or use other tools
first. The answer becomes the value of the suspended expression.

```python
prices = {"small": 5, "large": 9}
choice = await yield_to_model({"choose": list(prices)})
quantity = await yield_to_model({"unit_price": prices[choice]})
prices[choice] * quantity
```

The first tool result looks like this, with an opaque ID.

```json
{"status":"yielded","resume":"<id1>","data":{"choose":["small","large"]},"output":""}
```

1. The model calls `code(resume="<id1>", value="large")`. Python assigns
   `"large"` to `choice` and runs to the next yield.
2. The next tool result contains `{"unit_price":9}` in `data` and a new ID.
   The model calls `code(resume="<id2>", value=3)`. The result is `27`.

Both directions accept JSON values. Omitting `value` sends Python `None`.
Each yield includes only new printed output. Locals, the Python call
stack and resource limits survive the pause. Effects before a yield
are never replayed.

A resume ID belongs to one live session and works once. Use
`code(cancel="<id>")` to discard a pause. A worker expires after ten
minutes paused or when its agent is dropped. An agent holds up to four
paused workers. Restarting the server loses paused scripts.

### Discover and call tools

Each new `code` script starts with fresh variables. Reopen existing handles
with `await get_executor(name)` and `await get_mcp(name)`. Resuming a paused
script preserves its variables.

`tools()` is synchronous. Call it without `await`. It returns the live catalog, including deferred MCP actions.
`tools("words")` uses the same case-insensitive name and description
matching as `search_tools`. Each entry includes its name, description,
input schema and any deferred MCP instructions.

```python
[t["name"] for t in tools("lookup")]
```

Use `await call("docs__lookup", {"query": "setup"})` with an exact name
from discovery. Executor tools also accept their short names. Arguments
can be a JSON-compatible dictionary or keyword arguments.

```python
machine = await get_executor("machine1")
text = await machine.read_file("notes.txt")
await machine.write_file("summary.txt", text.splitlines()[0])
result = await machine.shell("wc -l < notes.txt")
int(result["output"])
```

`get_executor` calls `list_executors` and matches an exact name or ID.
Missing and ambiguous matches fail. The handle exposes `.name` and `.id`
and uses that ID for subsequent calls, even if a replacement connects
under the same name. Lookups and methods count toward the tool call limit.

Use `read_file(path, line=…, limit=…)`, `write_file(path, content)`,
`edit(path, before, after)` or `apply_patch(patch)` as allowed by the
model's tool settings. Other methods include `list_files`, `search`,
`cd`, `shell`, `process_read`, `process_write`, `process_stop`,
`close_editor` and `transfer_to(other, source, destination)`.
Use `await machine.call("analyze", path="src")` for other single-executor
tools. All calls still use the live tool catalog and permission checks.

### Hotplugged MCP servers in Python

An attachment name is a session alias. Verify the executable and arguments
on the selected executor before attaching. For example, check
`command -v wtl` and `wtl --help` with the executor's shell. If the installed
CLI provides the `mcp` subcommand, pass it as a separate argument.

```python
machine = await get_executor("machine1")
server = await machine.attach_mcp("wtl", ["wtl", "mcp"])
print(dir(server))
print(server.schemas)
```

For HTTP, pass `url=…` instead of a command. An attachment outlives the
script. In the next script, reopen it to see the current methods. For
example, if the schema lists `task_projects` with no required arguments:

```python
server = await get_mcp("wtl")
print(server.schemas["task_projects"]["inputSchema"])
print(await server.task_projects())
```

In code mode, `dir(server)` lists public MCP handle attributes and methods.
`server.schemas` maps each original tool name to its definition. Both are
local to the handle and synchronous. For a live search use `tools("wtl")`.
Methods accept keyword arguments. For names that conflict with handle
attributes or are invalid Python identifiers, use
`await server.call("tool-name", **arguments)`. Remove the attachment
with `await server.detach()`. MCP calls resolve by session alias, so
reusing an alias routes subsequent calls to the current attachment.

### Parallel calls and results

Use `asyncio.gather` for independent requests. Galaxy submits the ready
calls together and returns results in argument order.

```python
import asyncio
executors, mcps = await asyncio.gather(call("list_executors"), call("list_mcp"))
print(len(executors), len(mcps["attachments"]))
```

- A call returns structured content when available. A single text block
  becomes a decoded JSON value when possible or a Python string otherwise.
  File reads always return text, including JSON files.
  Other content is returned as a list of MCP content blocks.
- Each action goes through normal inspection and permissions, including
  after a resume. A denied, disabled or failed action raises `RuntimeError`
  at `await call(...)`; scripts can catch it with `try/except`. An uncaught
  error stops the script. Other calls in the same batch can still run. Call
  deferred actions directly or through `call_tool`. Recursive `code` is excluded.
- Workers start from the Galaxy binary with an empty environment. Direct
  host OS operations are denied at the operation boundary; importing a pure
  module or reading a pure attribute does not itself perform host I/O. Monty
  implements a subset of Python and has no access to installed packages.
- The `datetime` clock intentionally uses the session server's system clock
  in UTC. The system prompt's RFC 3339 `session_started_at` value is the
  persisted session start, not a live clock; it is labeled as potentially
  stale and the prompt directs the agent to use `code` for the session host's
  current time. Custom prompt templates receive `session_started_at`,
  `provider_name` and `model_name`. The latter two describe the selected
  configuration, not a provider-reported resolution of an alias.
- Scripts have 3 seconds of interpreter time across resumes and 64 host
  calls, counting discovery, notifications, yields, timers and each tool in a batch. Waiting for
  the model does not consume interpreter time. Source, cumulative output
  and individual requests each have a 64 KiB limit. Worker messages allow
  up to 512 KiB per outgoing batch and 4 MiB for incoming results.
  On Unix the worker also has a 512 MiB address-space limit and a
  5-second CPU limit.

## Choose the tool set

[Configure individual tools](../../docs/config.md#executor-tool-selection)
by provider and raw model ID. The [router](../backend/crates/glxy-acp/src/tool_router/mod.rs)
checks the active model when listing tools and again before dispatch.
The table below includes direct and code-only tools. With the
[built-in settings](../backend/crates/glxy/src/config/tool_defaults.toml),
`gpt*` models use `apply_patch` and other models use `edit`. The other
editing interface is disabled even inside `code`. Both can use `write`.

The following operations default to code-only access.

- File and environment discovery uses `list_files`, `search`, `analyze`,
  `list_skills`, `list_agents`, `list_peers` and `cd`.
- Process and editor management uses `process_write`, `process_stop`
  and `close_editor`.
- Deferred MCP discovery and invocation use `search_tools` and `call_tool`.
- Connection management uses `transfer`, `disconnect_executor`,
  `list_mcp`, `connect_mcp` and `disconnect_mcp`.

Inside `code`, inspect a schema with `tools("list_files")` or run
`await call("list_files", executor="e1", path=".")` using a live ID.
These operations still require the same permissions. The MCP wrapper
`call_tool` cannot invoke code-only executor tools.

`view_image` also checks the model's input capabilities.

| Operation | Tools |
| --- | --- |
| Inspect | `read`, `view_image`, `list_files`, `search`, `analyze` |
| Modify | `edit` for one exact replacement, `write` for a whole file, `apply_patch` for one existing file |
| Run | `shell` with optional `yield_ms` and `tty` |
| Manage processes | `process_read`, `process_write`, `process_stop` |
| [Editor drafts](editor-files.md) | `close_editor` to save or abort an open draft |
| Discover | `list_skills`, `list_agents` |
| Change directory | `cd` |
| Copy or pipe | `transfer` with two or more executors |
| Manage executors | `list_executors`, `connect_executor`, `disconnect_executor` |
| Coordinate a live team | `spawn_agent`, `list_peers`, `send_message` with ACP subagent support |
| Run Python and compose tool calls | `code` |
| Discover and invoke deferred MCP tools | `search_tools`, `call_tool` |
| Manage dynamic MCPs | `list_mcp`, `connect_mcp`, `disconnect_mcp` |

Use `list_executors` to find a live parent for `connect_executor` or a
detachable target for `disconnect_executor`.
Pass a live ID as `executor` for each single-executor call. Use
`cd(executor="e1", path="src")` to change one executor's working directory.
`list_executors` reports its initial `root` and current `cwd`. Relative paths
use `cwd`. The shell's `workdir` applies to one call. Shell commands can modify
files directly. Enforce permissions in the executor environment.

### Transfer between executors

`transfer` requires at least two live executors. Each endpoint
takes either a regular file path or a Bash command. Use distinct live IDs.
Each endpoint uses its own working directory.

```text
transfer(from_executor="e1", to_executor="e2",
         source={"path":"build/app.bin"}, destination={"path":"app.bin"})

transfer(from_executor="e1", to_executor="e2",
         source={"command":"tar -cf - src"}, destination={"command":"tar -xf -"})
```

File and command endpoints can be mixed. For example, stream a log file
into a command that counts matching lines. The session server relays up to
32 KiB at a time. The tool result contains the byte count, up to 8 KiB of
destination command stdout as text and a truncation flag. Command failures
can include stderr. The transfer times out after five minutes.

File destinations require an existing parent directory. Galaxy stages the
bytes in that directory and publishes only after the producer succeeds.
Existing files are protected unless `overwrite=true`. Copies transfer
contents only. Use an archive command when permissions or a directory tree
matter. Check archive provenance before extracting. Shell commands may have
partial effects even if a transfer fails. If either executor uses Ask,
one prompt covers both endpoints before dispatch.

### Image inputs

Paste a local image path into the TUI to attach it to the main conversation.
The TUI reads the file on the UI machine and sends an inline ACP image.
Attachments submitted during an active turn queue for the next turn.
Saved sessions retain the image even if the original file is deleted.
Direct messages to subagents and messages between agents carry text only.

Agents can call `view_image(executor="e2", path="screenshots/app.png")`
to inspect a regular file on a connected executor. Relative paths use that
executor's working directory. The executor's usual approval policy applies.
The model receives the image as a tool result. This works for subagents too.

Galaxy checks the provider's model listing for `architecture.input_modalities`
or `input_modalities` on OpenAI-compatible endpoints, then consults the
bundled model registry. If image support is unknown the tool stays hidden.
Use a [tool rule](../../docs/config.md#executor-tool-selection) to override
discovery for a proxy or an alias.

```toml
[providers.office.models."team/vision".tools]
view_image = true
```

Both paths accept PNG, JPEG, WebP and GIF up to 10 MiB and 32 megapixels.
Galaxy scales large images to fit 2048 × 768 and sends the first GIF frame
as PNG. Crop fine details before sending if needed.

### Inspect and edit

Inspect the executor filesystem with calls such as

```text
list_files(executor="e2", path="src")
search(executor="e2", path="src", query="fn run(")
read(executor="e2", path="src/main.rs", line=1, limit=40)
edit(executor="e2", path="src/main.rs", before="fn run()", after="fn run_once()")
```

`list_files` and `search` default to the current executor directory. Recursive walks
skip hidden and ignored files. Search matches literal, case-sensitive text
in UTF-8 files up to 1 MiB and returns paths with one-based line numbers.
The [inspector](../backend/crates/executor/src/server/handler/inspect.rs)
visits at most 20,000 entries and returns up to 500 lines and 64 KiB of
line data. Search reads at most 64 MiB total. Check `truncated` before
assuming the results are complete. Narrow `path` to inspect a smaller tree.

Use `apply_patch(executor="e2", patch=…)` with a
[`*** Update File` patch](editor-files.md#example). Each `@@` hunk must
match uniquely in order. Include exact context and prefix unchanged lines
with a space. The router validates the entire update before writing.
Creation, deletion, rename and multi-file patches are unsupported.

### Run and resume commands

```text
shell(executor="e2", command="cargo test --offline", workdir="/work", yield_ms=100)
  state=running  process=p7
process_read(executor="e2", process="p7", wait_ms=5000)
  state=exited  exit_code=0  truncated=false
```

Shell commands yield after 10,000 ms by default. Set `yield_ms=0` to
return immediately or `tty=true` to request a terminal. A yield leaves
the command running. The optional `timeout_secs` deadline continues after
the command yields and includes time spent waiting for an editor.

A job can be `running`, `waiting_for_editor`, `exited` or `failed`. Each
read consumes pending output. The [job manager](../backend/crates/glxy-acp/src/tool_router/jobs.rs)
retains the latest 64 KiB and reports output loss with `truncated`. Only
one call can read a given job at a time. Collect final results to release
handles. Each executor tracks up to 32 jobs per session.

## Executor contract

| Call | Contract |
| --- | --- |
| `list_executors()` | Return session-visible IDs, names, `via`, roots, working directories, approval policies, detach permissions and process inventory. An empty list is valid. |
| `connect_executor(via, name, uri, root)` | Connect to an authorized Unix socket, initialize the executor and validate the absolute root in its filesystem. Return a ready session-local ID and its route. Reject duplicate names. |
| `disconnect_executor(executor)` | Revoke the attachment and its descendants. Return affected IDs. Only model-created attachments can be detached this way. |
| `cd(executor, path)` | Validate a directory on the executor and return the new absolute working directory. The change lasts until disconnection. |
| `transfer(from_executor, to_executor, source, destination, overwrite?)` | Stream between [file or command endpoints](#transfer-between-executors) on distinct executors. |
| `shell(executor, command, workdir?, timeout_secs?, yield_ms?, tty?)` | Start a command. |
| `process_read(executor, process, wait_ms?)` | Wait up to 1,000 ms by default for completion or a pending editor. Return output and state. |
| `process_write(executor, process, input)` | Send exact input to stdin. Include a newline to submit a line. |
| `process_stop(executor, process)` | Request termination and collect state. Read again if still running. |
| `close_editor(executor, path, action)` | Save or abort the pending draft and return the command's next state. |

A display name can be reused. An executor ID cannot. Refresh inventory
after losing a connection. Never retry a stale call on another machine.
If the connection drops during a command its outcome may be unknown.

## Authority and failure handling

The session server resolves the live target before checking its
[approval policy](../../docs/config.md#executor-permissions). A tool name
alone cannot authorize a different executor. Dynamic MCP tools use the
executor that owns their attachment. The model can see the policy in
`list_executors` and cannot grant itself access.

- Treat a socket path as a request to use the selected dialer's local privileges.
  Accept absolute Unix socket URIs only. Before dialing, require user
  approval through ACP for the exact route, endpoint, label and root.
  The dialer rejects parent-directory traversal. Only approve socket paths
  in trusted directories where another user cannot replace the endpoint
  or redirect a symlink. A successful protocol handshake alone does not
  establish trust.
- Use the existing [Unix client](../backend/crates/glxy-acp/src/tool_router/config.rs)
  with bounded connect and initialize timeouts. Verify the root through
  executor filesystem RPC. The root sets the working directory. The environment
  enforces the security boundary. Route files directly to that executor without ACP mounts.
  Reject a failed handshake or invalid root without publishing a target.
- Keep agent attachments private to the calling session. Check names again
  at insertion to handle concurrent connects. On transport loss, remove
  the target from routing and refresh inventory. Never silently reopen a
  path that may now point to a different machine.
- On session close, close owned connections. Disconnecting does not stop
  a detached container or VM. The agent should arrange runtime-level expiry
  where available and report resources left running after failed cleanup.
- Attachment transfers no files or credentials. If the task requires local
  edits in the VM, use an authorized transfer
  and identify the revision tested. Matching paths imply no shared storage.

## Remaining work and verification

1. [Session setup](../backend/crates/glxy-acp/src/server.rs) starts with
   no connections. The TUI's `/executors` lists both user and model
   attachments in the active session. User attachments start in Ask.
   Model attachments use the ACP selection for that connection. The TUI
   presents `connect_allow` first only when the parent has Allow. Otherwise
   it presents `connect_ask` first. Rejection or cancellation stops the dial.
2. The [router](../backend/crates/glxy-acp/src/tool_router/mod.rs) advertises
   connection tools even when the session is empty. Executor changes invalidate the
   [extension cache](../backend/crates/glxy/src/agents/extension_manager.rs).
   The [reply loop](../backend/crates/glxy/src/agents/agent.rs) checks the
   revision before the next provider request and rebuilds the
   [tools and prompt](../backend/crates/glxy/src/agents/reply_parts.rs).
3. The [relay test](../backend/crates/executor/tests/relay.rs) exercises
   two hops with real Unix sockets. Repeat with the Podman bind mount
   and a forwarded VM socket for environment-specific validation.
4. **Evaluate tool choices.** Run the same tasks per model with each
   tool set. Record completion, malformed calls, edit retries,
   tool tokens and latency. Treat wrong-target execution, permission bypass
   and cross-session access as release blockers regardless of completion rate.

### Acceptance cases

- Connect from zero, use tools on the very next inference in the same reply,
  then remove the last target. Inventory remains available for another connection.
- Put different listeners at the same path on the server and parent.
  Verify explicit routing and reject omitted or denied routes without a
  dial. Attach a grandchild, lose its parent mid-handshake and verify
  no orphan is registered. Repeat after attachment with a pending editor
  and confirm a sibling remains responsive.
- Run commands on two machines with identical paths and different contents.
  Disconnect one during approval and reuse its label. No old call reaches
  the replacement. No guest read reaches the client filesystem.
- Switch models while a process is running. Keep server-side cancellation
  and cleanup available even when the new model cannot interact with it.
  A denied file remains denied through both patch and replacement tools.
- Race two connections with one name. Try another session's attachment
  ID, a denied socket, a non-executor listener and a missing guest root.
  Verify no unauthorized connection attempt or partial registration.
- Drop the forwarder mid-command. Verify the target becomes unavailable
  and the harness makes no assumption about the VM or command outcome.

## Other harnesses

- [OpenCode](https://opencode.ai/docs/tools/#patch) selects patch or
  edit/write by model while sharing edit permissions.
  [Codex model metadata](https://github.com/openai/codex/blob/main/codex-rs/models-manager/src/model_info.rs)
  separates shell and patch formats. Both inform tool selection.
- [Claude Code](https://code.claude.com/docs/en/tools-reference) separates
  delegation and worktree management. Its [MCP tool search](https://code.claude.com/docs/en/mcp#scale-with-mcp-tool-search)
  is worth considering if optional extensions dominate the prompt.
- [Daytona MCP](https://www.daytona.io/docs/mcp/#available-tools) exposes
  sandbox management alongside process and file tools.
  [Deep Agents](https://docs.langchain.com/oss/python/deepagents/sandboxes#lifecycle-and-scoping)
  describes sandbox ownership and lifetime. Galaxy needs to preserve several
  simultaneous targets within one session.
