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
glxy session --socket /tmp/galaxy.sock --config ./lab.toml -c tools.write=false
glxy --glxy-socket /tmp/galaxy.sock -c animations=false -c show_tooltips=false
```

Each `-c` (or `--set`) takes one `key=value`. Dotted keys merge into
existing tables. Later assignments take priority. Values use TOML syntax,
and simple strings such as `-c provider=local` can be unquoted. Quote the
whole assignment in the shell to preserve TOML quotes, for example
`-c 'providers.local.models."team/model.v1".tools.edit=false'`.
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

## Terminal interface

The TUI stores logs and other local state under `~/.glxy`.

The [TUI config loader](../glxy/backend/crates/core/src/config/mod.rs) reads
`model_provider`, `model`, `tui_theme`, `tui_terminal_title`, `tui_status_line`,
`tui_alternate_screen`, `animations`, `show_tooltips` and `disable_paste_burst`.
When starting a new session, the TUI sends any configured provider and model
over ACP. Leave both unset to use the server's selection. Choosing a model
in the picker can write that choice back to the TUI config. The command-line
`-m` or `--model` option overrides the startup model for that invocation.

A fresh interactive session prints a left-aligned spiral galaxy logo carrying
the application version. The spiral spins until you type anything or the first
transcript lines arrive, then freezes on its current frame; it is written into
the transcript once, so it stays readable while you type and scrolls away as
output arrives. It skips terminals narrower than 67 columns, resumed sessions
and launches with an initial prompt or image. Set `animations = false` in
`tui_config.toml` to start without the logo, or pass `-c animations=false` for
one run. Model, directory and usage are reported by the status line instead.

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
discovery = "direct"
uri = "https://example.invalid/mcp"
```

Background requests, such as session titles and tool-call summaries, use the
session's model. Set `fast_model` in the backend config to send them to
another model of the same provider instead. Fast requests that fail are retried
with the session's model. A declarative provider's own `fast_model` setting
takes precedence.

For model limits use positive integer `context_limit` and `max_tokens`.
Other settings include `temperature`, `max_turns` and `auto_compact_threshold`.
If enabling `toolshim`, configure `toolshim_ollama_model` for the interpreter.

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
combines the provider's configured model IDs, its backend default and the
live list. Exact duplicates appear once. Omit `models` to rely on discovery
and the default. To skip a broken list endpoint, set `dynamic_models = false`
under the provider.

An empty table like `[providers.office.models."team/shared"]` keeps an ID
in the picker even if a proxy omits it. Optional settings apply only to
that provider and raw model ID. Built-in providers accept the same model
tables without an `engine` declaration.

```toml
[providers.office.models."team/shared"]
context_limit = 32768
max_tokens = 4096
temperature = 0.3

[providers.office.models."team/shared".request_params]
top_p = 0.9

[providers.home.models."team/shared"]
context_limit = 8192
temperature = 0.7
```

The TUI saves `model_provider` and `model`
separately, preserving slashes and case in the raw ID. OpenAI Chat and
Responses requests accept extra JSON fields through `request_params`.
Galaxy reserves the model, conversation, tool list, storage and streaming
controls. Other protocols support their own provider-specific parameters.

### Custom providers

Define each provider under `[providers.<id>]` in `backend_config.toml`.
The table key is the provider ID. Use a unique ID distinct from
built-in providers. `glxy setup` edits the same tables.

```toml
provider = "local"
model = "<raw-model-id>"

[providers.local]
display_name = "Local inference"
engine = "openai"
base_url = "http://127.0.0.1:8000/v1/chat/completions"
requires_auth = false

[providers.local.models."<raw-model-id>"]
context_limit = 32768
```

Supported engines are `openai`, `anthropic` and `ollama`. For authenticated
OpenAI-compatible or Anthropic-compatible providers, set `requires_auth = true`.
Use a top-level `<provider-id>_api_key` reference or store credentials with
`glxy setup`. For example, put `local_api_key = "env(LAB_KEY)"` above
`[providers.local]`.

### Connecting to MCP servers

**Static MCPs** run on the session server. Configure them with `glxy setup`.
Choose how each stdio or Streamable HTTP server exposes its tools in
`glxy setup` or set `discovery` in its `backend_config.toml` table.

- `"direct"` (default) includes the server's tools in each model request
  and its instructions in the system prompt.
- `"deferred"` starts the server at the same time and exposes schemas
  and instructions through [Python code mode](../glxy/docs/model-tools.md#python-tool-calls-with-monty).

Both modes support `docs = await get_mcp("docs")` followed by
`await docs.lookup(query="setup")` in Python. Use `tools("lookup")` to
inspect the schema. Each action keeps its own permission rules.
Choose distinct names for configured servers and executor attachments.

```toml
[extensions.docs]
enabled = true
type = "stdio"
name = "docs"
cmd = "docs-mcp"
args = []
discovery = "deferred"
```

Discovery works without an executor for static MCPs. Galaxy handles
deferred calls in its own agent loop. External CLI and ACP agents that
manage their own tools receive only direct MCP configurations.

**Dynamic MCPs** belong to one live session and require one of its executors.
They always use deferred discovery. Run `/mcp list` to get the executor ID. Substitute that ID for `e2` below.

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

Plain `glxy` starts without executors. To supply an external executor, start it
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
- Use `/connect --here [--name NAME] [DIR]` to start a managed process on
  the session server. The default name is `local`. Provide an absolute
  server path when connecting through `--glxy-socket`. The default launcher
  allows omitting the path and supports `glxy --here` at startup.
- Managed executors run under the server account. They keep working when
  you close the frontend. The server stops them on disconnect or shutdown.
  Managed local processes inherit a limited environment with the server’s
  home, path, locale, terminal and XDG settings. Custom environment variables
  and SSH agent sockets are omitted. This is not a sandbox.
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

Use `glxy --ssh alice@lab`, `/connect --ssh alice@lab` or `/ssh alice@lab`.
OpenSSH runs on the **session server** using its SSH configuration, aliases,
agent, keys and known hosts. Enter passwords, passphrases and host-key replies
only at the dedicated prompt. The initiating TUI temporarily leaves the chat
screen and reads the answer with echo disabled. The answer travels over ACP
to the server. Use a trusted server and a protected ACP connection.

The server uploads its current executable to a private
`$HOME/.glxy-ssh.XXXXXXXX` directory and runs `glxy executor --listen stdio://`
with the remote home as the root. The SSH connection is independent of
any tunnel used between the frontend and session server.

The remote host needs a compatible
OS, architecture and runtime, a writable and executable home directory,
a POSIX shell, `mktemp`, `head -c`, `wc` and `chmod`.

Use `/disconnect alice@lab.example` or `/disconnect lab` to close the route.
On normal exit the remote shell removes the deployed binary and its temporary
directory. An interrupted deployment or abrupt process termination can leave
files behind.

The model can see the destination and remote workspace. OpenSSH handles
authentication on the session host with agent forwarding disabled. Galaxy does not pass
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
Configured executor tools remain visible so the [prompt prefix stays
stable](../glxy/docs/model-tools.md#keep-the-prompt-prefix-stable).
Calls that require an executor fail until one is attached.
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

The session server reads per-tool settings from `backend_config.toml`.
The [built-in defaults](../glxy/backend/crates/glxy/src/config/tool_defaults.toml)
keep common operations direct and move less frequent ones into `code`.
Raw model IDs matching `gpt*` get `apply_patch` and have `edit` disabled.
Other models get `edit` and have `apply_patch` disabled. Both keep `write`.
The [image tool](../glxy/docs/model-tools.md#image-inputs) requires detected
image support unless explicitly enabled.

| Setting | Effect |
| --- | --- |
| `true` | Advertise directly and allow through `code` where supported |
| `"code"` | Discover with `tools()` and invoke with `await call(...)` inside `code` only |
| `false` | Disable both routes |

For example, expose `transfer` directly, move `read` into Python and
enable both editing tools for models behind a particular proxy.

```toml
[tools]
transfer = true
read = "code"

[models."office/*".tools]
apply_patch = true
edit = true
```

If you disable `code`, explicitly set any code-only tools you still need
to `true`. Only `code` itself and individual dynamic MCP actions are
limited to boolean settings.

Matching is case-sensitive and uses the entire raw ID. If a proxy adds
an `openai/` prefix, add a separate `[models."openai/gpt*".tools]` rule.
Only a single trailing `*` after a nonempty prefix is supported. Shared
rules affect tools alone and never add IDs to the picker.

Galaxy resolves each tool independently. The first matching table that
sets the tool wins, in this order.

1. An exact provider and model, e.g. `[providers.office.models."team/shared".tools]`
2. An exact ID across providers, e.g. `[models."team/shared".tools]`
3. The longest matching prefix, e.g. `[models."team/*".tools]`
4. The provider default, e.g. `[providers.office.tools]`
5. The global default, `[tools]`
6. The built-in defaults

For a temporary override, use `-c 'models."gpt*".tools.edit=true'`.
Use the exact names from the [tool list](../glxy/docs/model-tools.md#choose-the-tool-set).
Executor tools are unprefixed. Dynamic MCP tools keep their `mcp_<connection>__`
prefix, such as `"mcp_lab__lookup"`; static MCP tools use their configured
extension prefix.

The `code` tool is enabled by default, including in sessions without an
executor. Both `search_tools` and `call_tool` default to `"code"`. To expose
them directly, set these switches globally or in a provider or model table.

```toml
[tools]
search_tools = true
call_tool = true
```

Disabling the wrappers leaves deferred actions callable through `code`.
To restrict an action, disable that action or deny it in permissions.

Tool selection applies to discovery and dispatch. User slash commands and
executor permissions remain independent. A model with shell access can still
modify files even when file editing tools are disabled. Keep `process_read`
and `process_stop` enabled to manage background jobs and `close_editor` to
resolve [editor drafts](../glxy/docs/editor-files.md).

### Session attachments

The model can use the following session attachment tools. Their names are
unprefixed, for example `connect_executor`.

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
