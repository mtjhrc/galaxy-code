//! Follow real attachments across the terminal, ACP, executor and provider.
use crate::galaxy::{Ctx, Executor, Galaxy};
use crate::llm::{Provider, Reply, Script};
use anyhow::Result;
use pretty_assertions::assert_eq;
use serde_json::json;

const TINY_PNG_BYTES: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 11, 73, 68, 65, 84, 120, 156, 99, 96, 0, 2, 0, 0, 5, 0, 1,
    122, 94, 171, 63, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII=";

pub async fn roundtrip(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start_with_backend_config(
        ctx,
        provider,
        Executor::Local,
        "[tools]\nview_image=true\n",
    )
    .await?;
    let executor = super::tools::local_executor(&glxy).await?;
    let path = glxy.workspace.join("sample.png");
    tokio::fs::write(&path, TINY_PNG_BYTES).await?;
    let tool = "executor-tools__view_image";
    glxy.script(
        Script::new()
            .on_user("describe attachment", Reply::text("attachment received"))
            .on_user(
                "inspect file",
                Reply::tool_call(tool, json!({"executor":executor,"path":"sample.png"})),
            )
            .on_tool_result(tool, Reply::text("file inspected"))
            .on_user("recall pictures", Reply::text("pictures retained")),
    )
    .await?;
    let tui = &glxy.tui;
    tui.type_text(&format!("\x1b[200~{}\x1b[201~", path.display()))
        .await?;
    tui.wait_for("[Image #1]").await?;
    tui.type_text("describe attachment").await?;
    tui.wait_for("describe attachment").await?;
    tui.press("Enter").await?;
    tui.wait_for("attachment received").await?;
    tui.submit("inspect file").await?;
    glxy.approve().await?;
    tui.wait_for("file inspected").await?;
    tokio::fs::remove_file(path).await?;
    tui.submit("/clear").await?;
    tui.wait_gone("file inspected").await?;
    tui.submit("/resume").await?;
    tui.wait_for(crate::llm::TITLE).await?;
    tui.press("Down").await?;
    tui.press("Enter").await?;
    tui.wait_for("file inspected").await?;
    tui.wait_for("[Image #1]").await?;
    tui.submit("recall pictures").await?;
    tui.wait_for("pictures retained").await?;
    let requests = glxy.model_requests().await?;
    let counts: Vec<_> = requests
        .iter()
        .map(|r| r.body.to_string().matches(PNG).count())
        .collect();
    assert_eq!(counts, vec![1, 1, 2, 2]);
    glxy.shutdown().await
}
