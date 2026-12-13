//! Tool calls executed by a local executor.

use anyhow::Context;
use anyhow::Result;
use pretty_assertions::assert_eq;
use serde_json::json;

use crate::galaxy::Ctx;
use crate::galaxy::Executor;
use crate::galaxy::Galaxy;
use crate::llm::Provider;
use crate::llm::Reply;
use crate::llm::Script;

const SHELL: &str = "executor-tools__shell";
const WRITE: &str = "executor-tools__write";
const CWD: &str = "executor-tools__cwd";

/// An approved shell command runs on the executor, and its output goes back
/// to the model.
pub async fn runs_shell(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    glxy.script(
        Script::new()
            .on_user(
                "compute the answer",
                Reply::tool_call(SHELL, json!({ "command": "echo e2e-$((6 * 7))" })),
            )
            .on_tool_result(SHELL, Reply::text("the answer is 42")),
    )
    .await?;

    glxy.tui.submit("compute the answer").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("the answer is 42").await?;

    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    let results = requests[1].tool_results();
    assert_eq!(results.len(), 1);
    // Only the shell evaluates the arithmetic.
    assert!(
        results[0].contains("e2e-42"),
        "unexpected tool result: {results:?}"
    );
    glxy.shutdown().await
}

/// A declined shell command does not run, and the model is told so.
pub async fn declines_shell(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let marker = glxy.workspace.join("declined");
    glxy.script(
        Script::new()
            .on_user(
                "touch the marker",
                Reply::tool_call(
                    SHELL,
                    json!({ "command": format!("touch {}", marker.display()) }),
                ),
            )
            .on_tool_result(SHELL, Reply::text("understood, not touching it")),
    )
    .await?;

    glxy.tui.submit("touch the marker").await?;
    glxy.tui.wait_for("Yes, proceed (y)").await?;
    glxy.tui.press("Escape").await?;
    glxy.tui.wait_for("understood, not touching it").await?;

    assert!(
        !tokio::fs::try_exists(&marker).await?,
        "declined command ran"
    );
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].tool_results().len(), 1);
    glxy.shutdown().await
}

/// The write tool creates the file, and the transcript shows the change.
pub async fn writes_file(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let path = glxy.workspace.join("notes.txt");
    glxy.script(
        Script::new()
            .on_user(
                "write the notes",
                Reply::tool_call(
                    WRITE,
                    json!({ "path": path.display().to_string(), "content": "first line\nsecond line\n" }),
                ),
            )
            .on_tool_result(WRITE, Reply::text("notes written")),
    )
    .await?;

    glxy.tui.submit("write the notes").await?;
    // The prompt names the tool and its arguments instead of a command.
    glxy.tui
        .wait_for("Would you like to allow this tool call?")
        .await?;
    let screen = glxy.tui.screen().await?;
    for expected in ["Tool: executor-tools: write", "content: first line"] {
        assert!(
            screen.contains(expected),
            "{expected:?} missing from\n{screen}"
        );
    }
    assert!(
        !screen.contains("$ "),
        "the prompt shows a command:\n{screen}"
    );
    glxy.approve().await?;
    glxy.tui.wait_for("notes written").await?;

    assert_eq!(
        tokio::fs::read_to_string(&path).await?,
        "first line\nsecond line\n"
    );
    insta::assert_snapshot!("tools_writes_file", glxy.transcript().await?);
    glxy.shutdown().await
}

/// Shell commands start in the session's working directory with the
/// executor's environment and no pager.
pub async fn shell_runs_in_workspace(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let command = r#"pwd; echo "home=$HOME pager=$PAGER git_pager=$GIT_PAGER""#;
    glxy.script(
        Script::new()
            .on_user(
                "where am I",
                Reply::tool_call(SHELL, json!({ "command": command })),
            )
            .on_tool_result(SHELL, Reply::text("located")),
    )
    .await?;

    glxy.tui.submit("where am I").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("located").await?;

    let requests = glxy.model_requests().await?;
    assert_eq!(
        requests[1].tool_results(),
        vec![format!(
            "{}\nhome={} pager=cat git_pager=cat\n",
            glxy.workspace.display(),
            glxy.home.display()
        )]
    );
    glxy.shutdown().await
}

/// `workdir` runs one command elsewhere without moving the working directory.
pub async fn shell_workdir(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    tokio::fs::create_dir(glxy.workspace.join("sub")).await?;
    glxy.script(
        Script::new()
            .on_user(
                "check both",
                Reply::tool_call(SHELL, json!({ "command": "pwd", "workdir": "sub" })),
            )
            .on_tool_result(SHELL, Reply::tool_call(SHELL, json!({ "command": "pwd" })))
            .on_tool_result(SHELL, Reply::text("checked")),
    )
    .await?;

    glxy.tui.submit("check both").await?;
    glxy.approve().await?;
    glxy.approve().await?;
    glxy.tui.wait_for("checked").await?;

    let workspace = glxy.workspace.display();
    let requests = glxy.model_requests().await?;
    assert_eq!(
        requests[2].tool_results(),
        vec![format!("{workspace}/sub\n"), format!("{workspace}\n")]
    );
    glxy.shutdown().await
}

/// `cwd` moves the executor for the rest of the session: shell commands run
/// there, relative paths resolve against it, and the model is reminded of it.
pub async fn changes_directory(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let sub = glxy.workspace.join("sub");
    tokio::fs::create_dir(&sub).await?;
    glxy.script(
        Script::new()
            .on_user(
                "move to sub",
                Reply::tool_call(CWD, json!({ "path": "sub" })),
            )
            .on_tool_result(CWD, Reply::tool_call(SHELL, json!({ "command": "pwd" })))
            .on_tool_result(
                SHELL,
                Reply::tool_call(WRITE, json!({ "path": "note.txt", "content": "here\n" })),
            )
            .on_tool_result(WRITE, Reply::text("moved")),
    )
    .await?;

    glxy.tui.submit("move to sub").await?;
    // cwd, shell and write each ask first in the default approval mode.
    glxy.approve().await?;
    glxy.approve().await?;
    glxy.approve().await?;
    glxy.tui.wait_for("moved").await?;

    assert_eq!(
        tokio::fs::read_to_string(sub.join("note.txt")).await?,
        "here\n"
    );
    let requests = glxy.model_requests().await?;
    let last = requests.last().context("no model requests")?;
    assert_eq!(
        last.tool_results(),
        vec![
            format!("Working directory of executor `local`: {}", sub.display()),
            format!("{}\n", sub.display()),
            "Wrote note.txt (1 lines)".to_string(),
        ]
    );
    let reminder = format!("Executor `local` working directory: {}", sub.display());
    assert!(
        last.body.to_string().contains(&reminder),
        "the model was not told about the new directory"
    );
    glxy.shutdown().await
}
