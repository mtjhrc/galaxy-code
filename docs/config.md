# Configuration

The terminal interface and session server own separate settings. They exchange
session choices over ACP. The session server also accepts a separate TOML file
listing the executors it should connect to.

| Owner | File | Contents |
| --- | --- | --- |
| TUI | `$GLXY_HOME/tui_config.toml` | Display settings and optional startup selection |
| Session server | `backend_config.toml` | Providers, models, tool profiles and static MCPs |
| Session server | `permission.toml` | Static MCP action rules |
| Session server | `secrets.toml` | File-based secrets when the keyring is disabled or unavailable |
| Session server | `custom_providers/<id>.toml` | User-defined provider definitions |
| Session server | `--executors-config FILE` | Executor connections and permission defaults |

Server files live in the platform configuration directory for `galaxy`
(typically `~/.config/galaxy` on Linux), except for the explicit executor
file. Bundled defaults and first-run settings use `defaults.toml` and
`init-config.toml`. Lifecycle hook discovery looks for `hooks.toml` in
each enabled configuration layer.

### Upgrading

Rename the TUI's `config.toml` to `tui_config.toml`. For the server, run
`glxy setup` again or convert `config.yaml` to `backend_config.toml`.
Convert any existing permission rules, file-based secrets, custom provider
definitions and hooks to TOML as well. Keep file-based secrets private
(mode `0600` on Unix). Galaxy does not import the old files automatically.
Review your permission rules before starting a session.

## Terminal interface

The TUI reads `tui_config.toml` in `GLXY_HOME`. If that variable is unset, it
checks `CODEX_HOME` and finally uses `~/.glxy`. An explicit home directory
must already exist.

The [TUI config loader](../glxy/backend/crates/core/src/config/mod.rs) reads
`model_provider`, `model`, `tui_theme`, `tui_terminal_title`, `tui_status_line`,
`tui_alternate_screen`, `animations`, `show_tooltips` and `disable_paste_burst`.
When starting a new session, the TUI sends any configured provider and model
over ACP. Leave both unset to use the server's selection. Choosing a model
in the picker can write that choice back to the TUI config. The command-line
`-m` or `--model` option overrides the startup model for that invocation.

For inline mode, use [`--no-alt-screen`](tui-alternate-screen.md). The TUI
currently uses automatic detection even when `tui_alternate_screen` is set.

## Session server

Run `glxy setup` to configure a provider, its credentials and a model.
`GLXY_PROVIDER` and `GLXY_MODEL` override the server defaults. The backend
uses the platform configuration, data and state directories for `galaxy`.
Setting `GALAXY_PATH_ROOT` places them under `config/`, `data/` and `state/`
within that root. Use the same setting for `setup` and `session` so they
find the same `config/backend_config.toml`.

For example, replace the placeholders in this server configuration with
the IDs from your provider. Keep top-level settings above any table headers.

```toml
GLXY_PROVIDER = "<provider-name>"
GLXY_MODEL = "<raw-model-id>"

[extensions.web]
enabled = true
type = "streamable_http"
name = "web"
description = "Web search"
uri = "https://example.invalid/mcp"
```

Background requests, such as session titles and tool-call summaries, use the
session's model. Set `GLXY_FAST_MODEL` in the backend config to send them to
another model of the same provider instead. Fast requests that fail are retried
with the session's model. A declarative provider's own `fast_model` setting
takes precedence.

If upgrading a Goose-based checkout, replace `GOOSE_PROVIDER` and `GOOSE_MODEL`
with `GLXY_PROVIDER` and `GLXY_MODEL` in your launch environment. Run
`glxy setup` again if the backend config still uses old keys.

### Connecting to MCP servers

**Static MCPs** run on the session server. Configure them with `glxy setup`.
The server loads enabled extensions during agent setup. The TUI sends
an empty MCP server list when creating a session. Use `/mcp` to see the
existing inventory.

**Dynamic MCPs** belong to one live session and require one of its executors.
Run `/mcp list` to get the executor ID. Substitute that ID for `e2` below.

```text
/mcp list
/mcp connect e2 code stdio python3 "/work/tools/code server.py"
/mcp connect e2 browser http http://127.0.0.1:8931/mcp
/mcp disconnect browser
/mcp disconnect code
```

The executor runs stdio commands in its workspace root using its own
environment. The TUI splits quoted arguments without shell expansion.
Streamable HTTP connections originate on the executor, so loopback addresses
refer to that host. Use a short unique name of up to 32 ASCII letters,
digits or hyphens. Keep secrets out of command arguments and URLs.

The [model tools](../glxy/docs/model-tools.md#dynamic-mcp-servers) and slash
commands share the dynamic inventory. Detaching an executor from the session
also removes MCPs attached to it or its descendants. Dynamic attachments
are discarded when the session unloads.

## Executors

Pass the file to `glxy session --socket PATH --executors-config FILE`. Each
`[[executor]]` table identifies a running executor. Use absolute socket paths
visible to the session server.

```toml
[[executor]]
name = "local"
uri = "unix:///path/to/local.sock"

[[executor]]
name = "container"
uri = "unix:///path/to/container.sock"
mounts = ["/home/user/project:/workspace"]
```

- The session server accepts `unix://` and `unixstream://` URIs. Specify
  `--listen unix:///path/to/socket` on the executor because its default
  listener uses WebSocket.
- The first registered name supplies initial skills. Use `/executors` to inspect the
  registry, `/connect NAME URI` to add or replace an executor, and
  `/disconnect NAME` to remove it. These changes are in memory. Start a new
  session to use the updated registry. Existing sessions can still use
  handles to disconnected executors. These commands manage server-level
  connections. Session attachments are listed by the model tool below.
- If the config file is omitted or missing, the server starts with an empty
  registry. A parse or connection error also leaves the entire registry
  empty. Check the server logs if a configured executor is missing.
- `mounts` maps absolute paths for ACP clients that support filesystem
  operations. The longest matching executor path wins. The server tries
  the client path first and falls back to the executor. A single path maps
  to itself. These entries do not mount host directories into containers.
  The bundled TUI does not advertise filesystem capabilities, so its file
  operations go to the executor.

The executor discovers skills in `~/.agents/skills` and `glxy/skills` under
its platform config directory. Agent definitions use `~/.agents/agents` and
`glxy/agents` respectively. These paths belong to the executor's environment.

### Executor permissions

Open **/permissions** or **/approvals** in a live session. Select
the executor, check its ID, route and workspace, then choose a policy.

| UI setting | TOML value | Model operations on this executor |
| --- | --- | --- |
| Ask every time | `"ask"` | Require one-time approval for every call, including reads |
| Allow all | `"allow"` | Skip routine approval on this executor |

The default is **Ask every time**. The UI applies changes to the current
session and live executor ID. Reusing an executor name does not transfer a
grant. To set a default for future sessions, edit the server's executor file.

```toml
[[executor]]
name = "workstation"
uri = "unix:///run/user/1000/workstation.sock"
permission = "ask"

[[executor]]
name = "disposable-vm"
uri = "unix:///run/user/1000/vm.sock"
permission = "allow"
```

**Allow all does not create a sandbox.** Verify the executor's filesystem,
ACP mounts, credentials and network access before enabling it. An executor
can reach everything its operating system account can access.

The policy covers shell and process calls, file tools, editor drafts and
dynamic MCP operations. It applies to new calls. Changing it does not stop
running processes. Inventory queries do not access the executor. Model
requests to attach or detach an executor always require confirmation.
New attachments start in Ask every time, independent of their parent.

Only an ACP client can change a live executor's policy. Explicit denials
and independent security checks remain in effect.

### Sessions without executors

A session with no executors can still chat and use static MCP tools.
Attaching an executor makes its tools available without switching modes.
The server asks before calling each static MCP tool unless the user has
configured a rule for that action in the backend's `permission.toml`.
For example, to allow search and require confirmation for fetching URLs
on an extension named `web`, use the exact advertised tool names.

```toml
[user]
always_allow = ["web__search"]
ask_before = ["web__fetch"]
never_allow = []
```

These rules apply across sessions. Allowing a static MCP action does
not grant access to any executor.

### Executor tool profiles

Set `GLXY_TOOL_PROFILES` in the session server's `backend_config.toml`. The server
uses the exact provider name and raw model ID. A model entry takes priority
over its provider default, followed by the top-level default. The built-in
default is `compact`. Replace the placeholders below with the names used
by your provider.

```toml
[GLXY_TOOL_PROFILES]
default = "compact"

[GLXY_TOOL_PROFILES.providers."<provider-name>"]
default = "terminal"

[GLXY_TOOL_PROFILES.providers."<provider-name>".models]
"<raw-model-id>" = "compact"
```

Choose `compact` for literal search and text replacement, or `terminal`
for interactive commands and single-file patches. Both support
[editor drafts](../glxy/docs/editor-files.md). See the
[tool list and examples](../glxy/docs/model-tools.md#choose-the-tool-set).
These profiles control which executor tools the model can call. A shell
can modify files in either profile, subject to the executor's permissions.

### Session attachments

The model can use the following tools from the `executor-tools` extension.
The provider sees the extension prefix, for example
`executor-tools__connect_executor`.

- `list_executors()` returns session-local executor IDs, names, routes,
  roots, permission settings, process inventory and whether the model may detach each target.
- `connect_executor(via, name, uri, root)` requests one-time ACP approval
  and attaches a running executor. `via` is required. Use `"server"` for
  a socket on the session host or an executor ID for a socket on that
  executor. The absolute Unix socket URI belongs to the selected host.
  The absolute working directory belongs to the child. Galaxy verifies
  it during attachment. The guest controls its own filesystem permissions.
- `disconnect_executor(executor)` drops a model-created attachment and its
  descendants. It does not stop the VM or container. Losing a parent also
  invalidates its subtree. Reconnecting creates a fresh ID.

For example, after starting a container through a workstation's shell, use
the workstation ID as `via` and the socket path visible on that workstation.
Pass the returned child ID as `executor` on each targeted call, including
process and editor calls. Relative paths resolve from that executor's root.
Set `workdir` on individual shell commands. A parent relays the child's
traffic, so only approve routes and sockets you trust. No host files are
automatically mounted or copied. See the [Podman example](../glxy/docs/model-tools.md#example-with-rootless-podman).
