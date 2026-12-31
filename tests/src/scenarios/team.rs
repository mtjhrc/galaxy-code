//! Exercise the real session broker and the terminal agent switcher together.
use anyhow::Result;
use serde_json::json;

use crate::galaxy::{Ctx, Executor, Galaxy};
use crate::llm::{Provider, Reply, Script};

pub async fn switch(ctx: Ctx, provider: Provider) -> Result<()> {
    let mut glxy = Galaxy::start(ctx, provider, Executor::None).await?;
    let spawn = "executor-tools__spawn_agent";
    glxy.script(
        Script::new()
            .on_user(
                "delegate now",
                Reply::tool_call(spawn, json!({"title":"Scout","instructions":"check files"})),
            )
            .on_tool_result(spawn, Reply::text("main finished")),
    )
    .await?;
    // Each agent has its own inference sequence and can run concurrently.
    glxy.script(
        Script::new()
            .on_user("check files", Reply::text("initial child response"))
            .on_user("follow up here", Reply::text("direct child response"))
            .on_user(
                "delegate deeper",
                Reply::tool_call(
                    spawn,
                    json!({"title":"Writer","instructions":"write report"}),
                ),
            )
            .on_tool_result(spawn, Reply::text("child delegated")),
    )
    .await?;
    glxy.script(
        Script::new()
            .on_user("write report", Reply::text("unopened grandchild response"))
            .on_user("after resume", Reply::text("continued grandchild")),
    )
    .await?;
    let tui = &glxy.tui;
    tui.submit(&format!("/connect --here {}", glxy.workspace.display()))
        .await?;
    tui.wait_for("Connected executor 'local'.").await?;
    let executor = super::tools::local_executor(&glxy).await?;
    tui.submit("delegate now").await?;
    tui.wait_for("main finished").await?;
    tui.submit("/agent").await?;
    tui.wait_for("2 idle").await?;
    tui.press("Down").await?;
    tui.press("Enter").await?;
    tui.wait_for("initial child response").await?;
    tui.submit("follow up here").await?;
    tui.wait_for("direct child response").await?;
    tui.wait_for("follow up here").await?;
    tui.submit("delegate deeper").await?;
    tui.wait_for("Scout → Writer").await?;
    tui.submit("/agent").await?;
    tui.wait_for("3 idle").await?;
    tui.press("Up").await?;
    tui.press("Enter").await?;
    tui.wait_for("main finished").await?;
    tui.wait_gone("direct child response").await?;
    glxy.replace_tui().await?;
    let tui = &glxy.tui;
    tui.wait_gone("main finished").await?;
    tui.submit("/resume").await?;
    tui.wait_for("Resume a previous session").await?;
    tui.wait_for(crate::llm::TITLE).await?;
    tui.press("Down").await?;
    tui.press("Enter").await?;
    tui.wait_for("main finished").await?;
    assert_eq!(super::tools::local_executor(&glxy).await?, executor);
    tui.submit("/agent").await?;
    tui.wait_for("3 idle").await?;
    tui.press("Down").await?;
    tui.press("Enter").await?;
    tui.wait_for("initial child response").await?;
    tui.wait_for("follow up here").await?;
    tui.wait_for("direct child response").await?;
    tui.submit("/subagents").await?;
    tui.wait_for("3 idle").await?;
    tui.press("Down").await?;
    tui.press("Enter").await?;
    tui.wait_for("unopened grandchild response").await?;
    tui.submit("after resume").await?;
    tui.wait_for("continued grandchild").await?;
    glxy.shutdown().await
}
