//! Tool calls executed by a local executor.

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
            .on_tool_result(Reply::text("the answer is 42")),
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
            .on_tool_result(Reply::text("understood, not touching it")),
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
            .on_tool_result(Reply::text("notes written")),
    )
    .await?;

    glxy.tui.submit("write the notes").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("notes written").await?;

    assert_eq!(
        tokio::fs::read_to_string(&path).await?,
        "first line\nsecond line\n"
    );
    insta::assert_snapshot!("tools_writes_file", glxy.transcript().await?);
    glxy.shutdown().await
}

/// Shell commands should run in the session's working directory. Ignored
/// until the shell backend stops hardcoding `/` as the working directory.
pub async fn shell_runs_in_workspace(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    glxy.script(
        Script::new()
            .on_user(
                "where am I",
                Reply::tool_call(SHELL, json!({ "command": "pwd" })),
            )
            .on_tool_result(Reply::text("located")),
    )
    .await?;

    glxy.tui.submit("where am I").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("located").await?;

    let requests = glxy.model_requests().await?;
    let results = requests[1].tool_results();
    let workspace = glxy.workspace.display().to_string();
    assert!(
        results.iter().any(|result| result.contains(&workspace)),
        "pwd was not {workspace}: {results:?}"
    );
    glxy.shutdown().await
}
