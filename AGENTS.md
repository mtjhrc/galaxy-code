# Galaxy Code (`glxy`)

The Rust workspace builds one binary with three process roles.

- The console TUI, forked from Codex, connects to the session server over a Unix socket.
- The glxy backend, forked from Goose, drives the model loop, stores sessions and routes tool calls. It is the only backend.
- A separate executor provides command and filesystem access. A session can start without an executor.

The TUI and session server use ACP with custom extensions. See the [crate map](glxy/README.md)
and [ACP status](glxy/docs/acp-migration.md). Some inherited names remain in stored data and wire methods.

- *CRITICAL*: NEVER handle backwards compatiblity for possibly imaginary backends that dont exist anymore (codex app-server protocol)
- *CRITICAL*: do not introduce shims/stubs for compatibility between components just use the components directly and fix the API! - we are forking
  everything here and do not need compatibility!  
- *CRITICAL* do not F***ING INTRODUCE COMAPTIBILITY LAYERS between internal components inside this project
- *CRITICAL* do not hardcode any model names in the code outside of test under any cirmustances outside of tests! this will confuse users and may cause security incidents! if you find such code treat is a a critical bug!  
- *CRITICAL* frontend may never read backends config and backend may never read frontend's config! if necessary to comunicate something it should be done over the ACP protocol!
- *CRITICAL* NEVER silently swallow errors by substituting fabricated values! If a timestamp fails to parse, propagate the error — do NOT fall back to `Utc::now()`. If a field is missing, return an error or `None` — do NOT invent data. If code expects an event that should arrive from elsewhere, do NOT synthesize a fake one (this hides bugs and can cause deadlocks). Hardcoded fallback values that mask failures are treated as critical bugs.

### Commit messages

Keep the subject on one line of at most 72 columns. Leave a blank line
before the body and wrap prose at 72 columns. Keep URLs and trailers
intact on their own lines.

For commits involving an agent, put one of these trailers immediately above
`Signed-off-by`. Use the harness and model for the current session.

- Use `Generated-By: <harness>: <model>` when the agent authored the change.
- Use `Assisted-By: <harness>: <model>` when a human authored the change with agent help.

```text
Generated-By: Codex: GPT-6.3-Astra
Signed-off-by: Your Name <you@example.com>
```

### Code
In the glxy folder where the rust code lives:
- Install any commands the repo relies on (for example `just`, `rg`, or `cargo-insta`) if they aren't already available before running instructions here.
- Always collapse if statements per https://rust-lang.github.io/rust-clippy/master/index.html#collapsible_if
- Always inline format! args when possible per https://rust-lang.github.io/rust-clippy/master/index.html#uninlined_format_args
- Use method references over closures when possible per https://rust-lang.github.io/rust-clippy/master/index.html#redundant_closure_for_method_calls
- Avoid bool or ambiguous `Option` parameters that force callers to write hard-to-read code such as `foo(false)` or `bar(None)`. Prefer enums, named methods, newtypes, or other idiomatic Rust API shapes when they keep the callsite self-documenting.
- When possible, make `match` statements exhaustive and avoid wildcard arms.
- Newly added traits should include doc comments that explain their role and how implementations are expected to use them.
- When writing tests, prefer comparing the equality of entire objects over fields one by one.
- When making a change that adds or changes an API, ensure that the documentation in the `docs/` folder is up to date if applicable.
- If you change `ConfigToml` or nested config types, run `just write-config-schema` to update `glxy/backend/crates/core/config.schema.json`. The generator and recipe currently need to be restored. See [the backlog](ACP_DELEGATION_TODO.md#settings-and-updates).
- Do not create small helper methods that are referenced only once.
- Avoid large modules:
  - Prefer adding new modules instead of growing existing ones.
  - Target Rust modules under 500 LoC, excluding tests.
  - If a file exceeds roughly 800 LoC, add new functionality in a new module instead of extending
    the existing file unless there is a strong documented reason not to.
  - This rule applies especially to high-touch files that already attract unrelated changes, such
    as `glxy/tui_frontend/tui/src/app.rs`, `glxy/tui_frontend/tui/src/bottom_pane/chat_composer.rs`,
    `glxy/tui_frontend/tui/src/bottom_pane/footer.rs`, `glxy/tui_frontend/tui/src/chatwidget.rs`,
    `glxy/tui_frontend/tui/src/bottom_pane/mod.rs`, and similarly central orchestration modules.
  - When extracting code from a large module, move the related tests and module/type docs toward
    the new implementation so the invariants stay close to the code that owns them.
- When running Rust commands (e.g. `just fix` or `cargo test`) be patient with the command and never try to kill them using the PID. Rust lock can make the execution slow, this is expected.

Run `just fmt` (in `glxy` directory) automatically after you have finished making Rust code changes; do not ask for approval to run it. Additionally, run the tests:

1. Run the test for the specific project that was changed. For example, if changes were made in `glxy/tui_frontend/tui`, run `cargo test -p galaxy-code-tui`.
2. Once those pass, if any changes were made in common, core, or protocol, run the complete test suite with `cargo test` (or `just test` if `cargo-nextest` is installed). Avoid `--all-features` for routine local runs because it expands the build matrix and can significantly increase `target/` disk usage; use it only when you specifically need full feature coverage. project-specific or individual tests can be run without asking the user, but do ask the user before running the complete test suite.

Before finalizing a large change to `glxy`, run `just fix -p <project>` (in `glxy` directory) to fix any linter issues in the code. Prefer scoping with `-p` to avoid slow workspace‑wide Clippy builds; only run `just fix` without `-p` if you changed shared crates. Do not re-run tests after running `fix` or `fmt`.

## TUI style conventions

See `glxy/tui_frontend/tui/styles.md`.

## TUI code conventions

- Use concise styling helpers from ratatui’s Stylize trait.
  - Basic spans: use "text".into()
  - Styled spans: use "text".red(), "text".green(), "text".magenta(), "text".dim(), etc.
  - Prefer these over constructing styles with `Span::styled` and `Style` directly.
  - Example: patch summary file lines
    - Desired: vec!["  └ ".into(), "M".red(), " ".dim(), "tui/src/app.rs".dim()]

### TUI Styling (ratatui)

- Prefer Stylize helpers: use "text".dim(), .bold(), .cyan(), .italic(), .underlined() instead of manual Style where possible.
- Prefer simple conversions: use "text".into() for spans and vec![…].into() for lines; when inference is ambiguous (e.g., Paragraph::new/Cell::from), use Line::from(spans) or Span::from(text).
- Computed styles: if the Style is computed at runtime, using `Span::styled` is OK (`Span::from(text).set_style(style)` is also acceptable).
- Avoid hardcoded white: do not use `.white()`; prefer the default foreground (no color).
- Chaining: combine helpers by chaining for readability (e.g., url.cyan().underlined()).
- Single items: prefer "text".into(); use Line::from(text) or Span::from(text) only when the target type isn’t obvious from context, or when using .into() would require extra type annotations.
- Building lines: use vec![…].into() to construct a Line when the target type is obvious and no extra type annotations are needed; otherwise use Line::from(vec![…]).
- Avoid churn: don’t refactor between equivalent forms (Span::styled ↔ set_style, Line::from ↔ .into()) without a clear readability or functional gain; follow file‑local conventions and do not introduce type annotations solely to satisfy .into().
- Compactness: prefer the form that stays on one line after rustfmt; if only one of Line::from(vec![…]) or vec![…].into() avoids wrapping, choose that. If both wrap, pick the one with fewer wrapped lines.

### Text wrapping

- Always use textwrap::wrap to wrap plain strings.
- If you have a ratatui Line and you want to wrap it, use the helpers in tui/src/wrapping.rs, e.g. word_wrap_lines / word_wrap_line.
- If you need to indent wrapped lines, use the initial_indent / subsequent_indent options from RtOptions if you can, rather than writing custom logic.
- If you have a list of lines and you need to prefix them all with some prefix (optionally different on the first vs subsequent lines), use the `prefix_lines` helper from line_utils.

## Tests

### Snapshot tests

This repo uses snapshot tests (via `insta`), especially in `glxy/tui_frontend/tui`, to validate rendered output.

**Requirement:** any change that affects user-visible UI (including adding new UI) must include
corresponding `insta` snapshot coverage (add a new snapshot test if one doesn't exist yet, or
update the existing snapshot). Review and accept snapshot updates as part of the PR so UI impact
is easy to review and future diffs stay visual.

When UI or text output changes intentionally, update the snapshots as follows:

- Run tests to generate any updated snapshots:
  - `cargo test -p galaxy-code-tui`
- Check what’s pending:
  - `cargo insta pending-snapshots -p galaxy-code-tui`
- Review changes by reading the generated `*.snap.new` files directly in the repo, or preview a specific file:
  - `cargo insta show -p galaxy-code-tui path/to/file.snap.new`
- Only if you intend to accept all new snapshots in this crate, run:
  - `cargo insta accept -p galaxy-code-tui`

If you don’t have the tool:

- `cargo install cargo-insta`

### Test assertions

- Tests should use pretty_assertions::assert_eq for clearer diffs. Import this at the top of the test module if it isn't already.
- Prefer deep equals comparisons whenever possible. Perform `assert_eq!()` on entire objects, rather than individual fields.
- Avoid mutating process environment in tests; prefer passing environment-derived flags or dependencies from above.

  let request = mock.single_request();
  // assert using request.function_call_output(call_id) or request.json_body() or other helpers.
