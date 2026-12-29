# Configuration

On Linux, Galaxy reads two settings files in `$XDG_CONFIG_HOME/galaxy`,
normally `~/.config/galaxy`. Each process reads only its own file on its
own machine. The TUI sends session choices over ACP.

| File | Owner | Contents |
| --- | --- | --- |
| `tui_config.toml` | TUI | Display settings and optional startup selection |
| `backend_config.toml` | Session server and setup | Providers, models, permissions, tool selection, static MCPs and hook definitions |

Use lowercase setting names. Keep the original case of provider and model
IDs, MCP tool names, HTTP headers and environment variable names.

## Command-line overrides

Use `--config PATH` to choose a TOML file for the process being launched.
The file must exist, except when creating it with `glxy setup`. A custom
file does not relocate runtime state or credentials.

```sh
glxy setup --config ./lab.toml
glxy session --socket /tmp/galaxy.sock --config ./lab.toml -c tools.default.write=false
glxy --glxy-socket /tmp/galaxy.sock -c animations=false -c show_tooltips=false
```

Each `-c` (or `--set`) takes one `key=value`. Dotted keys merge into
existing tables. Later assignments take priority. Values use TOML syntax,
and simple strings such as `-c provider=local` can be unquoted. Quote the
whole assignment in the shell to preserve TOML quotes, for example
`-c 'tools.providers.local.models."team/model.v1".edit=false'`.
Overrides apply in memory for that run. Setup and the TUI model picker
still save explicit edits to the selected file. The TUI's `-m` flag takes
priority over its configured startup model. Executor and debug commands
have no settings file.

## Credentials and environment

Galaxy reads application settings from TOML and command-line arguments.
A matching environment variable never overrides a setting. To obtain an
API key from the session server's environment, explicitly reference it
at the top level of the backend file.

```toml
openai_api_key = "env(MY_OPENAI_KEY)"
anthropic_api_key = "env(WORK_API_KEY)"
```

Use a case-sensitive variable name consisting of letters, digits and
underscores, starting with a letter or underscore. Galaxy resolves the
reference when reading that credential and keeps the value as text.
A missing, invalid or empty reference fails the lookup even if the
keyring has an entry. Other strings have no environment interpolation.
Keep raw credentials out of TOML and command lines.

Omit the reference to use stored credentials. The system keyring is the
default. With `disable_keyring = true`, keep `secrets.toml` private
(mode `0600` on Unix) in the Galaxy data directory, normally
`~/.local/share/galaxy` on Linux.

Standard system variables still control home and XDG directories, executable
search, terminal behavior and network proxies. External programs and cloud
SDKs can have their own authentication and environment conventions.
To select a Google credentials file in Galaxy, set
`google_application_credentials` to its path in the backend file.
For isolation, use separate `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`
and `XDG_STATE_HOME` directories.

## Upgrading

Remove the `GLXY_` prefix from backend settings and lowercase the names.
For example, replace `GLXY_MODEL` with `model`, `OPENAI_HOST` with
`openai_host` and `[GLXY_TOOLS.default]` with `[tools.default]`.
Move values previously supplied by environment into TOML or use `-c`.
`GLXY_HOME`, `CODEX_HOME` and `GALAXY_PATH_ROOT` no longer select paths.

Galaxy does not import old files automatically. Keep a backup and review
permissions before starting a session.

1. Move the TUI's previous `config.toml` or `tui_config.toml` from its data
   directory to the new settings directory as `tui_config.toml`.
2. Keep the existing `backend_config.toml`, or convert the older `config.yaml`
   to TOML. Move any file-based secrets to the data directory.
3. Move custom provider definitions into [provider tables](#custom-providers).
4. Remove `--executors-config` from launch commands. Use [live connections](#executors)
   in each session. Executor names and grants are no longer stored in settings.
5. Move the old `[user]` section of `permission.toml` to `[permissions.user]`
   and any lifecycle hook definitions to the backend's `[hooks]` table.
   Hook discovery uses the backend file wherever the hooks engine is enabled.

Invalid backend TOML stops server startup. Restore `backend_config.toml.bak`
manually only after checking its MCP rules.

## Terminal interface

The TUI stores logs and other local state under `~/.glxy`.

The [TUI config loader](../glxy/backend/crates/core/src/config/mod.rs) reads
`model_provider`, `model`, `tui_theme`, `tui_terminal_title`, `tui_status_line`,
`tui_alternate_screen`, `animations`, `show_tooltips` and `disable_paste_burst`.
When starting a new session, the TUI sends any configured provider and model
over ACP. Leave both unset to use the server's selection. Choosing a model
in the picker can write that choice back to the TUI config. The command-line
`-m` or `--model` option overrides the startup model for that invocation.

A fresh interactive session shows a spiral galaxy above the composer for
up to five seconds. Typing or pasting dismisses it immediately. It skips
small terminals, resumed sessions and launches with an initial prompt or
image. Set `animations = false` in `tui_config.toml` to disable animations,
or pass `-c animations=false` for one run.

For inline mode, use [`--no-alt-screen`](tui-alternate-screen.md). The TUI
currently uses automatic detection even when `tui_alternate_screen` is set.

## Session server

Run `glxy setup` to configure a provider, its credentials and a model.
Use the same backend file for `setup` and `session`.

For example, replace the placeholders in this server configuration with
the IDs from your provider. Keep top-level settings above any table headers.

```toml
provider = "<provider-name>"
model = "<raw-model-id>"

[extensions.web]
enabled = true
type = "streamable_http"
name = "web"
description = "Web search"
uri = "https://example.invalid/mcp"
```

Background requests, such as session titles and tool-call summaries, use the
session's model. Set `fast_model` in the backend config to send them to
another model of the same provider instead. Fast requests that fail are retried
with the session's model. A declarative provider's own `fast_model` setting
takes precedence.

For model limits use positive integer `context_limit` and `max_tokens`.
Other settings include `temperature`, `max_turns`, `auto_compact_threshold`,
`subagent_provider`, `subagent_model` and `subagent_max_turns`. If enabling
`toolshim`, configure `toolshim_ollama_model` for the interpreter.

### Find local models

Start your inference server on the session host. Run `glxy setup` there and
choose **Find local models**. Select the API address, filter the returned
model IDs by typing, then confirm a chat model as the backend default.
The wizard checks these loopback addresses in parallel.

| Typical server | Model list on `127.0.0.1` |
|---|---|
| [Ollama](https://docs.ollama.com/api/openai-models) | `11434/v1/models` |
| [Lemonade](https://lemonade-server.ai/docs/integrations/wut/) | `13305/api/v1/models` |
| [oMLX](https://github.com/jundot/omlx) or vLLM | `8000/v1/models` |
| [Gufo](https://github.com/gufo-org/gufo/blob/main/docs/server/clients.md) or llama.cpp | `8080/v1/models` |
| LM Studio | `1234/v1/models` |

These are port hints. Check the address before selecting it. Scans send
no credentials, bypass proxies and refuse redirects. For a protected
server, select the address and enter the name of an API key environment
variable. If only chat requests require a key, choose **Enter a local
port** and enable authentication. This also supports nonstandard ports
with either `/v1` or `/api/v1`.

Discovery only requests model lists. It does not start engines, download
models, or test chat or tool support. Some servers also list embedding
and other non-chat models. Use **Scan again** after installing a model.

Confirmation saves one OpenAI-compatible provider, its ID and the selected
model in the backend file. Rerunning for the same port and API path reuses
the provider. The session server fetches the live model list for the
picker. Use **Enter a model ID manually** if the list omits a working
model. Leave the TUI startup selection unset to follow the server default.

### Model discovery and overrides

Opening `/model` requests a fresh list from the active provider. Galaxy
keeps configured IDs even when the proxy omits them. It combines custom
provider model entries, matching `predefined_models`, the backend default
for that provider and the live list. Exact duplicates appear once. You
can omit `models` on a custom provider to rely on discovery alone. Set
`dynamic_models = false` inside a custom provider table to skip the list
request entirely. This is useful for proxies with a broken listing API.

Use one `[[predefined_models]]` entry per provider and raw model ID. An
entry with just `provider` and `name` adds a missing choice. Optional
settings override the defaults for that pair. For example, two providers
can offer the same ID with different limits.

```toml
[[predefined_models]]
provider = "office"
name = "team/shared"
context_limit = 32768
max_tokens = 4096
temperature = 0.3
request_params = { top_p = 0.9 }

[[predefined_models]]
provider = "home"
name = "team/shared"
context_limit = 8192
```

Use the provider ID from the backend config. Add a `provider` to any
previously unscoped entries. The TUI saves `model_provider` and `model`
separately, preserving slashes and case in the raw ID. OpenAI Chat and
Responses requests accept extra JSON fields through `request_params`.
Galaxy reserves the model, conversation, tool list, storage and streaming
controls. Other protocols support their own provider-specific parameters.

### Custom providers

Define each provider under `[providers.<id>]` in `backend_config.toml`.
The table key is the provider ID. When moving a standalone provider file,
omit its top-level `name` and prefix child tables such as `[[models]]` with
`providers.<id>.`. Keep the model names. Use a unique ID distinct from
built-in providers. `glxy setup` edits the same tables.

```toml
provider = "local"
model = "<raw-model-id>"

[providers.local]
display_name = "Local inference"
engine = "openai"
base_url = "http://127.0.0.1:8000/v1/chat/completions"
requires_auth = false

[[providers.local.models]]
name = "<raw-model-id>"
context_limit = 32768
```

Supported engines are `openai`, `anthropic` and `ollama`. For authenticated
OpenAI-compatible or Anthropic-compatible providers, set `requires_auth = true`.
Use a top-level `<provider-id>_api_key` reference or store credentials with
`glxy setup`. For example, put `local_api_key = "env(LAB_KEY)"` above
`[providers.local]`. Remove the old `api_key_env` field.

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

Each new session starts with no executors. Start an executor separately
with `glxy executor --listen unix:///absolute/path/to/executor.sock`.
Connect it in the active TUI session with the same socket URI.

```text
/connect local unix:///absolute/path/to/executor.sock
/executors
/permissions
/disconnect local
```

- With `/connect NAME URI` the session server dials the socket. The TUI uses the session working
  directory as the executor root. Other ACP clients can specify an absolute
  `root` and optional `mounts` in the connect request.
- Use `/connect --local lab unix:///absolute/path/to/executor.sock` to dial
  on the TUI machine. The TUI forwards the open stream over the existing
  ACP connection and uses its workspace directory as the executor root.
  The server needs no access to the socket path. Check `/executors` for
  `via client` or `via server`. Both kinds start in Ask.
- Choose a unique name. Disconnecting removes that executor and every
  connection routed through it. The external runtime remains under your
  control. Other sessions keep their own connections.
- `mounts` maps absolute paths for ACP clients that support filesystem
  operations. The longest matching executor path wins. The server tries
  the client path first and falls back to the executor. A single path maps
  to itself. These entries do not mount host directories into containers.
  The bundled TUI does not advertise filesystem capabilities, so its file
  operations go to the executor.

The executor discovers skills in `~/.agents/skills` and `glxy/skills` under
its platform config directory. Agent definitions use `~/.agents/agents` and
`glxy/agents` respectively. These paths belong to the executor's environment.

### Working directories and transfers

Use `/cd lab /workspace/project` to change the directory on the executor named
`lab`. Use `/executors` to check each current directory. Paths can be relative
and may contain spaces. Galaxy checks the directory on the executor. A failed
change leaves the previous directory intact.

The model can use `cd(executor, path)`. The current directory starts at the
attachment root and lasts for that connection. It applies to subsequent
relative file paths, shell commands, new stdio MCP servers and transfers.
Existing processes, other executors and the session directory stay unchanged.
A shell's `workdir` override only applies to that command. The directory
does not restrict which files the executor can access.

With two or more live executors, the model can [copy files or pipe commands](../glxy/docs/model-tools.md#transfer-between-executors).
If either end requires approval, a single prompt shows both endpoints and
working directories. Check the source, destination and commands before
approving. Both ends can have side effects when commands are involved.

### SSH executors

In the TUI, enter `/ssh alice@lab.example` or `/ssh lab` using an existing
OpenSSH host alias. Keep ports, jump hosts and identity files in your SSH
configuration. Enter passwords or passphrases only at OpenSSH's prompt.
The TUI pauses input while OpenSSH uses the terminal. The command accepts
one destination and has no password or key argument.

The TUI reads its own executable using Rust's `std::env::current_exe()`
and uploads a fresh copy on each connection. The remote shell creates a
private `$HOME/.glxy-ssh.XXXXXXXX` directory and runs
`glxy executor --listen stdio://` there with the remote home as the
executor root. OpenSSH encrypts the link from the TUI to the executor.
The TUI relays the executor's standard streams over the existing ACP
connection. There is no additional socket or listener. Protect the ACP
connection separately if it crosses a network.

The remote host needs a compatible
OS, architecture and runtime, a writable and executable home directory,
a POSIX shell, `mktemp`, `head -c`, `wc` and `chmod`.

Use `/disconnect alice@lab.example` or `/disconnect lab` to close the route.
On normal exit the remote shell removes the deployed binary and its temporary
directory. An interrupted deployment or abrupt process termination can leave
files behind.

The model can see the destination and remote workspace. OpenSSH handles
authentication locally with agent forwarding disabled. Galaxy does not pass
the password or private key to the model. This does not isolate files
already accessible to an executor. A model with unrestricted shell access
under your local account could read that account's SSH files or use its
agent socket. Keep sensitive credentials outside executor environments.

### Executor permissions

Open **/permissions** or **/approvals** in a live session. Select
the executor, check its ID, route and workspace, then choose a policy.

| UI setting | Model operations on this executor |
| --- | --- |
| Ask every time (default) | Require one-time approval for every call, including reads |
| Allow all | Skip routine approval on this executor |

The policy belongs to one live executor ID in the current session.
Reusing a name or socket gives the connection a fresh ID. User connections
through `/connect` and `/ssh` start with **Ask every time**.

For a model's `connect_executor` request, choose **Connect and ask for each
operation**, **Connect and allow all operations on this connection**, or
**Reject**. The TUI highlights Allow first if the parent executor has Allow.
It highlights Ask for a direct server connection or a parent with Ask.
The user must confirm. Changing the parent policy later leaves the child's
policy unchanged.

**Allow all does not create a sandbox.** Verify the executor's filesystem,
ACP mounts, credentials and network access before enabling it. An executor
can reach everything its operating system account can access.

The policy covers shell and process calls, file tools, editor drafts and
dynamic MCP operations. It applies to new calls. Changing it does not stop
running processes. Inventory queries do not access the executor. Model
requests to attach or detach an executor always require confirmation.

Only an ACP client can change a live executor's policy. Explicit denials
and independent security checks remain in effect.

### Sessions without executors

A session with no executors can still chat and use static MCP tools.
Attaching an executor makes its tools available without switching modes.
The server asks before calling each static MCP tool unless the user has
configured a rule for that action in `backend_config.toml`.
For example, to allow search and require confirmation for fetching URLs
on an extension named `web`, use the exact advertised tool names.

```toml
[permissions.user]
always_allow = ["web__search"]
ask_before = ["web__fetch"]
never_allow = []
```

These rules apply across sessions. Allowing a static MCP action does
not grant access to any executor.

### Executor tool selection

All executor tools are enabled by default when their resources are available.
To change what the model can call, set individual booleans in the session
server's `backend_config.toml`. Remove any old `tool_profiles` table.
Use exact provider names and raw model IDs, quoting them to preserve dots.

```toml
[tools.default]
write = false
connect_mcp = false

[tools.providers."<provider-name>".default]
write = true

[tools.providers."<provider-name>".models."<raw-model-id>"]
edit = false
apply_patch = true
```

Each key is resolved independently. A model setting overrides its provider,
which overrides the global setting. In this example the selected model
inherits `write = true` and `connect_mcp = false`. Use the names from the
[tool list](../glxy/docs/model-tools.md#choose-the-tool-set) without the
`executor-tools__` prefix. For a dynamic MCP tool, use its exact name
such as `"mcp_lab__lookup"`. Static server MCPs have separate settings.

Tool selection applies to discovery and dispatch. User slash commands and
executor permissions remain independent. A model with shell access can still
modify files even when file editing tools are disabled. Keep `process_read`
and `process_stop` enabled to manage background jobs and `close_editor` to
resolve [editor drafts](../glxy/docs/editor-files.md).

### Session attachments

The model can use the following tools from the `executor-tools` extension.
The provider sees the extension prefix, for example
`executor-tools__connect_executor`.

- `list_executors()` returns session-local executor IDs, names, routes,
  roots, current directories, permission settings, process inventory and whether the model may detach each target.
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
process and editor calls. Relative paths resolve from that executor's current directory.
Set `workdir` on individual shell commands. A parent relays the child's
traffic, so only approve routes and sockets you trust. No host files are
automatically mounted or copied. See the [Podman example](../glxy/docs/model-tools.md#example-with-rootless-podman).
