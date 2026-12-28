//! Which model the session server asks for each request.

use std::time::Duration;

use anyhow::Result;
use pretty_assertions::assert_eq;
use tokio::time::Instant;

use crate::galaxy::Ctx;
use crate::galaxy::Executor;
use crate::galaxy::Galaxy;
use crate::llm::MODEL;
use crate::llm::Provider;
use crate::llm::Reply;
use crate::llm::Script;

const FAST_MODEL: &str = "e2e-fast-model";

/// Without a configured fast model, titles use the session's model.
pub async fn titles_use_session_model(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::None).await?;
    assert_eq!(
        chat_and_title_models(&glxy).await?,
        (MODEL.to_string(), MODEL.to_string())
    );
    glxy.shutdown().await
}

/// `GLXY_FAST_MODEL` in the backend config moves titles to that model, and
/// the conversation stays on the session's model.
pub async fn titles_use_configured_fast_model(ctx: Ctx, provider: Provider) -> Result<()> {
    let config = format!("GLXY_FAST_MODEL = '{FAST_MODEL}'\n");
    let glxy = Galaxy::start_with_backend_config(ctx, provider, Executor::None, &config).await?;
    assert_eq!(
        chat_and_title_models(&glxy).await?,
        (MODEL.to_string(), FAST_MODEL.to_string())
    );
    glxy.shutdown().await
}

/// Sends one message and returns the models named by the conversation
/// request and by the title request that follows it.
async fn chat_and_title_models(glxy: &Galaxy) -> Result<(String, String)> {
    glxy.script(Script::new().on_user("ping", Reply::text("pong")))
        .await?;
    glxy.tui.submit("ping").await?;
    glxy.tui.wait_for("pong").await?;

    let chat = glxy.model_requests().await?;
    anyhow::ensure!(
        chat.len() == 1,
        "expected one chat request, got {}",
        chat.len()
    );
    // The title is requested in the background, so wait for it to arrive.
    let deadline = Instant::now() + Duration::from_secs(30);
    let title = loop {
        if let Some(title) = glxy.background_requests().await?.into_iter().next() {
            break title;
        }
        anyhow::ensure!(Instant::now() < deadline, "no title request within 30s");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    Ok((chat[0].model()?, title.model()?))
}
