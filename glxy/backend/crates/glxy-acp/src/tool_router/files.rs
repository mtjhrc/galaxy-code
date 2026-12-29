//! Model file tools. Editor paths are opaque references to live jobs and
//! must never pass through cwd resolution or the disk filesystem router.
#[path = "patch.rs"]
mod patch;

use std::path::PathBuf;

use agent_client_protocol::v1::schema::Diff;
use agent_client_protocol::v1::schema::ToolCallContent;
use agent_client_protocol::v1::schema::ToolCallLocation;
use agent_client_protocol::v1::schema::ToolCallUpdateFields;
use agent_client_protocol::v1::schema::ToolKind;
use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use galaxy_code_executor_protocol::ProcessId;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use glxy::agents::ToolCallContext;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::JsonObject;

use super::backend::apply_line_limit;
use super::backend::RpcToolBackend;
use super::connections::Target;
use super::params::parse_args;
use super::params::string_replace;
use super::params::FileEditParams;
use super::params::FileReadParams;
use super::params::FileWriteParams;
use super::to_absolute;
use super::ToolRouter;
use crate::tools::AcpAwareToolMeta;
use patch::Patch;

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub(super) struct PatchArgs {
    /// One *** Begin Patch / *** Update File: <path> / @@ / *** End Patch update.
    /// Use exact, unique context. Prefix lines with space, - or +. Paths can be editor:// drafts.
    patch: String,
}

enum Operation<'a> {
    Read {
        line: Option<u32>,
        limit: Option<u32>,
    },
    Write(String),
    Edit {
        before: String,
        after: String,
    },
    Patch(Patch<'a>),
}

enum Destination {
    Editor { process: ProcessId, revision: u64 },
    Disk(AbsolutePathBuf),
}

impl ToolRouter {
    pub(super) async fn file_call(
        &self,
        target: &Target,
        cwd: &std::path::Path,
        name: &str,
        arguments: Option<JsonObject>,
        ctx: &ToolCallContext,
    ) -> Result<CallToolResult> {
        let patch_args: PatchArgs;
        let (path, operation) = match name {
            "read" => {
                let FileReadParams { path, line, limit } =
                    parse_args(arguments).map_err(anyhow::Error::msg)?;
                (path, Operation::Read { line, limit })
            }
            "write" => {
                let FileWriteParams { path, content } =
                    parse_args(arguments).map_err(anyhow::Error::msg)?;
                (path, Operation::Write(content))
            }
            "edit" => {
                let FileEditParams {
                    path,
                    before,
                    after,
                } = parse_args(arguments).map_err(anyhow::Error::msg)?;
                ensure!(!before.is_empty(), "Expected nonempty text to replace");
                (path, Operation::Edit { before, after })
            }
            "apply_patch" => {
                patch_args = parse_args(arguments).map_err(anyhow::Error::msg)?;
                let patch = Patch::parse(&patch_args.patch)?;
                (patch.path.to_owned(), Operation::Patch(patch))
            }
            _ => bail!("Unknown file tool {name}"),
        };

        // Hold the lock across both halves of a read-modify-write.
        let _guard = match operation {
            Operation::Read { .. } => None,
            _ => Some(target.file_lock.lock().await),
        };
        let handle = &target.handle;
        let backend = RpcToolBackend {
            client: handle.client.clone(),
        };
        let (destination, display_path, original) = if path.starts_with("editor:") {
            ensure!(path.starts_with("editor://"), "Expected an editor:// path");
            let process = target.jobs.editor(&path)?;
            let draft = handle.client.editor_read(&process, &path).await?;
            if let Operation::Read { line, limit } = operation {
                let content = apply_line_limit(&draft.content, line, limit);
                return Ok(CallToolResult::success(vec![
                    Content::text(content).with_priority(0.0)
                ]));
            }
            (
                Destination::Editor {
                    process,
                    revision: draft.revision,
                },
                PathBuf::from(&path),
                Some(draft.content),
            )
        } else {
            let resolved = self.resolve_path(cwd, &path)?;
            let absolute = to_absolute(&resolved).map_err(anyhow::Error::msg)?;
            let original = match operation {
                Operation::Read { line, limit } => {
                    let content = handle
                        .fs_router
                        .fs_read(&backend, &absolute, line, limit)
                        .await?;
                    return Ok(CallToolResult::success(vec![
                        Content::text(content).with_priority(0.0)
                    ]));
                }
                Operation::Write(_) => None,
                Operation::Edit { .. } | Operation::Patch(_) => Some(
                    handle
                        .fs_router
                        .fs_read(&backend, &absolute, None, None)
                        .await?,
                ),
            };
            (Destination::Disk(absolute), resolved, original)
        };
        let content = match operation {
            Operation::Read { .. } => unreachable!("read returned its contents"),
            Operation::Write(content) => content,
            Operation::Edit { before, after } => string_replace(
                original.as_deref().context("Missing edit source")?,
                &before,
                &after,
            )
            .map_err(anyhow::Error::msg)?,
            Operation::Patch(patch) => {
                patch.apply(original.as_deref().context("Missing patch source")?)?
            }
        };
        self.update_tool_call(
            ctx,
            ToolCallUpdateFields::new()
                .kind(ToolKind::Edit)
                .locations(vec![ToolCallLocation::new(&display_path)]),
        );
        let mut diff = Diff::new(&display_path, &content);
        if let Some(old) = original {
            diff = diff.old_text(old);
        }
        let line_count = content.lines().count();
        match destination {
            Destination::Editor { process, revision } => {
                handle
                    .client
                    .editor_write(&process, &path, revision, content)
                    .await?;
            }
            Destination::Disk(absolute) => {
                handle
                    .fs_router
                    .fs_write(&backend, &absolute, content)
                    .await?
            }
        }
        self.update_tool_call(
            ctx,
            ToolCallUpdateFields::new().content(vec![ToolCallContent::Diff(diff)]),
        );
        Ok(CallToolResult::success(vec![Content::text(format!(
            "Wrote {path} ({line_count} lines)"
        ))
        .with_priority(0.0)])
        .with_acp_aware_meta())
    }
}
