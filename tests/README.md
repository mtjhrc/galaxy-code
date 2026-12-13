# End-to-end tests

One runner binary drives the real `glxy` executable. Each test starts a
session server, an optional local executor and the TUI in a headless PTY
([`tui-test-rs`](https://docs.rs/tui-test-rs)). The real provider code talks to
[MockServer](https://www.mock-server.com), which mocks the OpenAI, Anthropic,
Gemini and Ollama APIs. This is a separate Cargo workspace with its own
`Cargo.lock`. It uses no crates from `glxy/`.

## Running

```sh
just e2e                       # build glxy, run every test
just e2e tools::               # name filter
just e2e --ignored             # known bugs only
just e2e --list
```

The runner accepts the usual libtest options, such as `--exact` and
`--test-threads`. Without `just`, build `glxy` with
`cargo build --locked -p galaxy-code-cli` in `glxy/` and run
`cargo run --locked --manifest-path tests/Cargo.toml -- [ARGS]`.

| Variable | Purpose |
| --- | --- |
| `GLXY_E2E_BIN` | Binary under test. Defaults to `glxy/target/debug/glxy` |
| `GLXY_E2E_CACHE` | MockServer cache. Defaults to `~/.cache/glxy-e2e` |
| `GLXY_E2E_MOCKSERVER_ARCHIVE` | Use a downloaded bundle instead of fetching one |

## Isolation

- **MockServer.** The runner pins the version and each platform's SHA-256 in
  [`src/mockserver.rs`](src/mockserver.rs). It downloads the bundle once
  (about 130 MB, with its own Java runtime) and verifies it before
  extraction. One server runs from a temporary directory. Each test uses
  its own URL prefix. Requests without a matching expectation return 404
  and are never forwarded.
- **Processes.** Each test gets a temporary home and backend root. Each
  process starts with an empty environment plus `PATH` and fake
  credentials. HTTP(S) proxies point at a closed port. The processes die
  with the test's thread.
- **Failures.** A failing test keeps its directory with logs and prints the
  path. Passing tests leave nothing behind.

## Writing tests

Add a scenario in [`src/scenarios/`](src/scenarios) and register it in
`mod.rs` for every provider or for one. A scenario calls `Galaxy::start`,
scripts the model with `Script`, then uses `tui.submit`, `tui.wait_for` and
`approve` in the TUI. It checks `model_requests()`, files and snapshots,
and ends with `shutdown()`. Use `Script` replies for the conversation. The
harness already answers the session server's title and tool summary
requests.

Review snapshot changes with `INSTA_UPDATE=new just e2e`, then run
`cargo insta review` in this directory.

## CI

The tests run on Linux and macOS on x86_64 and aarch64. They need `tar`
and network access for the first MockServer download. Cache
`GLXY_E2E_CACHE` between runs. Set `CI=true` so that a snapshot mismatch
fails without writing files.

```sh
(cd glxy && cargo build --locked -p galaxy-code-cli)
CI=true GLXY_E2E_CACHE="$PWD/.cache/glxy-e2e" \
  cargo run --locked --manifest-path tests/Cargo.toml
```
