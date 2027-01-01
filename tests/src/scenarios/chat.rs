//! Conversations without an executor.

use anyhow::Result;
use pretty_assertions::assert_eq;

use crate::galaxy::Ctx;
use crate::galaxy::Executor;
use crate::galaxy::Galaxy;
use crate::llm::Provider;
use crate::llm::Reply;
use crate::llm::Script;
use crate::request::ModelRequest;

/// The reply is rendered, and only session tools are available without an executor.
pub async fn replies(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::None).await?;
    glxy.script(Script::new().on_user("ping", Reply::text("pong from the mock")))
        .await?;

    glxy.tui.submit("ping").await?;
    glxy.tui.wait_for("pong from the mock").await?;
    insta::assert_snapshot!("chat_replies", glxy.transcript().await?);

    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 1);
    let prompt = requests[0].last_user_text()?;
    assert!(prompt.ends_with("ping"), "unexpected prompt: {prompt}");
    let expected = [
        "call_tool",
        "code",
        "connect_executor",
        "list_executors",
        "list_mcp",
        "list_peers",
        "search_tools",
        "send_message",
        "spawn_agent",
    ];
    let executor_tools: Vec<String> = requests[0]
        .tool_names()
        .into_iter()
        .filter(|name| expected.contains(&name.as_str()))
        .collect();
    assert_eq!(executor_tools, expected);
    glxy.shutdown().await
}

/// Earlier turns are sent back to the model as history.
pub async fn remembers_history(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::None).await?;
    glxy.script(
        Script::new()
            .on_user("first question", Reply::text("first answer"))
            .on_user("second question", Reply::text("second answer")),
    )
    .await?;

    glxy.tui.submit("first question").await?;
    glxy.tui.wait_for("first answer").await?;
    glxy.tui.submit("second question").await?;
    glxy.tui.wait_for("second answer").await?;

    let history: Vec<Vec<String>> = glxy
        .model_requests()
        .await?
        .iter()
        .map(ModelRequest::assistant_texts)
        .collect();
    assert_eq!(history, vec![vec![], vec!["first answer".to_string()]]);
    glxy.shutdown().await
}

/// A failed model request is reported, and the session keeps working.
pub async fn recovers_from_provider_errors(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::None).await?;

    // Nothing is scripted yet, so MockServer answers 404.
    glxy.tui.submit("unanswered").await?;
    glxy.tui.wait_for("Resource not found (404)").await?;

    glxy.script(Script::new().on_user("try again", Reply::text("recovered")))
        .await?;
    glxy.tui.submit("try again").await?;
    glxy.tui.wait_for("recovered").await?;
    glxy.shutdown().await
}
