use super::parse_args;
use super::Target;
use super::ToolRouter;
use anyhow::ensure;
use anyhow::Result;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use galaxy_code_utils_image::attachment;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::JsonObject;
use std::path::Path;

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub(super) struct ViewImage {
    /// Image file path, absolute or relative to this executor's working directory.
    path: String,
}

impl ToolRouter {
    pub(super) async fn view_image(
        &self,
        target: &Target,
        cwd: &Path,
        args: Option<JsonObject>,
    ) -> Result<CallToolResult> {
        let ViewImage { path } = parse_args(args).map_err(anyhow::Error::msg)?;
        ensure!(
            !path.is_empty() && !path.starts_with("editor:"),
            "Expected an image file path"
        );
        let path = self.resolve_path(cwd, &path)?;
        let bytes =
            super::transfer::read_bounded(target, path.clone(), attachment::MAX_BYTES).await?;
        let image = tokio::task::spawn_blocking(move || attachment::encode(&path, bytes)).await??;
        Ok(CallToolResult::success(vec![Content::image(
            STANDARD.encode(image.bytes),
            image.mime,
        )]))
    }
}
