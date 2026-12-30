//! Monty runs inside a worker of the real session server.
use anyhow::Result;
use pretty_assertions::assert_eq;
use serde_json::json;

use crate::galaxy::Ctx;
use crate::galaxy::Executor;
use crate::galaxy::Galaxy;
use crate::llm::Provider;
use crate::llm::Reply;
use crate::llm::Script;

const CODE: &str = "executor-tools__code";

/// One provider call can discover, execute and postprocess several tool results.
pub async fn compose(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let code = r#"import math
import asyncio
inventory, mcps = await asyncio.gather(call("list_executors"), call("list_mcp"))
executor = inventory[0]["executor"]
assert executor == mcps["executors"][0]["executor"]
shell = [t for t in tools("shell") if t["name"] == "executor-tools__shell"][0]
result = await call(shell["name"], executor=executor, command="echo 49")
print("sqrt", int(math.sqrt(int(result["output"]))))
sum(range(10))"#;
    glxy.script(
        Script::new()
            .on_user("run program", Reply::tool_call(CODE, json!({"code":code})))
            .on_tool_result(CODE, Reply::text("program finished")),
    )
    .await?;
    glxy.tui.submit("run program").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("program finished").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].tool_results(), ["sqrt 7\n45"]);
    glxy.shutdown().await
}

fn settings() -> String {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../glxy/backend/crates/glxy-acp/tests/test_data/echo_mcp.py");
    format!(
        r#"
[tools]
search_tools = false
call_tool = false
[permissions.user]
always_allow = ["lazy__echo"]
never_allow = ["lazy__restricted"]
[extensions.lazy]
type = "stdio"
name = "lazy"
enabled = true
discovery = "deferred"
cmd = "python3"
args = ["{}", "lazy"]
"#,
        script.display()
    )
}

pub async fn denied(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy =
        Galaxy::start_with_backend_config(ctx, provider, Executor::None, &settings()).await?;
    let code = r#"await call("lazy__restricted", text="forbidden")"#;
    glxy.script(
        Script::new()
            .on_user("try denied", Reply::tool_call(CODE, json!({"code":code})))
            .on_tool_result(CODE, Reply::text("denial checked")),
    )
    .await?;
    glxy.tui.submit("try denied").await?;
    glxy.tui.wait_for("denial checked").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    let results = requests[1].tool_results();
    assert_eq!(results.len(), 1);
    assert!(results[0].contains("declined"), "{results:?}");
    glxy.shutdown().await
}

/// A deferred MCP is usable even with no executor or discovery wrappers.
pub async fn deferred(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy =
        Galaxy::start_with_backend_config(ctx, provider, Executor::None, &settings()).await?;
    let code = r#"echo = tools("lazy__echo")[0]
print(await call(echo["name"], {"text": "first"}))
tools("lazy__repeat")[0]["name"]"#;
    glxy.script(
        Script::new()
            .on_user("use deferred", Reply::tool_call(CODE, json!({"code":code})))
            .on_tool_result(CODE, Reply::text("deferred finished")),
    )
    .await?;
    glxy.tui.submit("use deferred").await?;
    glxy.tui.wait_for("deferred finished").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].tool_results(), ["echo: first\nlazy__repeat"]);
    glxy.shutdown().await
}

pub async fn declined(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let code = r#"executor = (await call("list_executors"))[0]["executor"]
command = await yield_to_model("which command?")
await call("shell", executor=executor, command=command)
"should not continue""#;
    let pause: serde_json::Value =
        serde_json::from_str(&code_turn(&glxy, "request command", json!({"code":code})).await?)?;
    glxy.script(
        Script::new()
            .on_user(
                "try program",
                Reply::tool_call(
                    CODE,
                    json!({"resume":pause["resume"],"value":"touch declined"}),
                ),
            )
            .on_tool_result(CODE, Reply::text("program stopped")),
    )
    .await?;
    glxy.tui.submit("try program").await?;
    glxy.tui.wait_for("Yes, proceed (y)").await?;
    glxy.tui.press("Escape").await?;
    glxy.tui.wait_for("program stopped").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 4);
    let results = requests[3].tool_results();
    assert_eq!(results.len(), 2);
    assert!(!results[1].contains("should not continue"));
    assert!(!tokio::fs::try_exists(glxy.workspace.join("declined")).await?);
    glxy.shutdown().await
}

pub async fn dynamic(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let id = super::tools::local_executor(&glxy).await?;
    tokio::fs::write(
        glxy.workspace.join("echo.py"),
        include_str!("../../../glxy/backend/crates/glxy-acp/tests/test_data/echo_mcp.py"),
    )
    .await?;
    glxy.tui
        .submit(&format!("/mcp connect {id} demo stdio python3 echo.py"))
        .await?;
    glxy.tui.wait_for("Connected MCP demo").await?;
    let code = r#"echo = tools("mcp_demo__echo")[0]
print(await call(echo["name"], text="dynamic"))
tools("mcp_demo__repeat")[0]["name"]"#;
    glxy.script(
        Script::new()
            .on_user("run dynamic", Reply::tool_call(CODE, json!({"code":code})))
            .on_tool_result(CODE, Reply::text("dynamic checked")),
    )
    .await?;
    glxy.tui.submit("run dynamic").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("dynamic checked").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].tool_results(),
        ["echo: dynamic\nexecutor-tools__mcp_demo__repeat"]
    );
    glxy.shutdown().await
}

pub async fn disabled(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy =
        Galaxy::start_with_backend_config(ctx, provider, Executor::None, "[tools]\ncode = false\n")
            .await?;
    glxy.script(
        Script::new()
            .on_user("replay", Reply::tool_call(CODE, json!({"code":"1 + 1"})))
            .on_tool_result(CODE, Reply::text("replay checked")),
    )
    .await?;
    glxy.tui.submit("replay").await?;
    glxy.tui.wait_for("replay checked").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    assert!(!requests[0].tool_names().iter().any(|name| name == CODE));
    let results = requests[1].tool_results();
    assert_eq!(results.len(), 1);
    assert!(results[0].contains("unavailable"), "{results:?}");
    glxy.shutdown().await
}

async fn code_turn(glxy: &Galaxy, prompt: &str, args: serde_json::Value) -> Result<String> {
    use anyhow::Context;
    let done = format!("finished {prompt}");
    glxy.script(
        Script::new()
            .on_user(prompt, Reply::tool_call(CODE, args))
            .on_tool_result(CODE, Reply::text(&done)),
    )
    .await?;
    glxy.tui.submit(prompt).await?;
    glxy.tui.wait_for(&done).await?;
    glxy.model_requests()
        .await?
        .last()
        .context("no requests")?
        .tool_results()
        .pop()
        .context("no code result")
}

pub async fn coroutine(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::None).await?;
    let code = r#"async def choose():
    print("first")
    answer = await yield_to_model({"options": [6, 7]})
    print("second")
    multiplier = await yield_to_model(answer["number"])
    assert await call("list_executors") == []
    return multiplier * answer["number"]

await choose()"#;
    let first = code_turn(&glxy, "begin coroutine", json!({"code":code})).await?;
    let first: serde_json::Value = serde_json::from_str(&first)?;
    assert!(first["resume"].is_string());
    assert_eq!(
        first,
        json!({"status":"yielded","resume":first["resume"],"data":{"options":[6,7]},"output":"first\n"})
    );
    let second = code_turn(
        &glxy,
        "choose number",
        json!({"resume":first["resume"],"value":{"number":7}}),
    )
    .await?;
    let second: serde_json::Value = serde_json::from_str(&second)?;
    assert_ne!(first["resume"], second["resume"]);
    assert_eq!(
        second,
        json!({"status":"yielded","resume":second["resume"],"data":7,"output":"second\n"})
    );
    let replay = code_turn(
        &glxy,
        "replay first",
        json!({"resume":first["resume"],"value":2}),
    )
    .await?;
    assert!(replay.contains("already used"), "{replay}");
    let result = code_turn(
        &glxy,
        "multiply",
        json!({"resume":second["resume"],"value":6}),
    )
    .await?;
    assert_eq!(result, "42");
    glxy.shutdown().await
}

pub async fn cancel(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::None).await?;
    let pause: serde_json::Value = serde_json::from_str(
        &code_turn(
            &glxy,
            "pause here",
            json!({"code":"await yield_to_model(None)"}),
        )
        .await?,
    )?;
    let cancelled = code_turn(&glxy, "cancel now", json!({"cancel":pause["resume"]})).await?;
    assert_eq!(cancelled, "Cancelled paused script");
    let replay = code_turn(&glxy, "resume cancelled", json!({"resume":pause["resume"]})).await?;
    assert!(replay.contains("already used"), "{replay}");
    glxy.shutdown().await
}
