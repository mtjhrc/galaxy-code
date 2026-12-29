use super::Target;
use super::ToolRouter;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use galaxy_code_acp_protocol::FsGetMetadataParams;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub(super) struct Change {
    /// Absolute path or a path relative to the executor's current directory.
    pub path: String,
}

impl Target {
    pub(super) fn cwd(&self) -> PathBuf {
        self.cwd.read().unwrap().clone()
    }
}

impl ToolRouter {
    pub(crate) async fn user_cd(&self, name: &str, path: &str) -> Result<PathBuf> {
        let target = self
            .connections
            .routes
            .read()
            .await
            .targets
            .iter()
            .find(|t| t.handle.name == name)
            .cloned()
            .with_context(|| format!("Unknown executor {name:?}"))?;
        self.change_dir(&target, &target.cwd(), path).await
    }

    pub(super) async fn change_dir(
        &self,
        target: &Target,
        previous: &Path,
        path: &str,
    ) -> Result<PathBuf> {
        ensure!(!path.is_empty(), "expected a directory");
        let next = self.resolve_path(previous, path)?;
        let absolute = super::to_absolute(&next).map_err(anyhow::Error::msg)?;
        let metadata = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            target
                .handle
                .client
                .fs_get_metadata(FsGetMetadataParams { path: absolute }),
        )
        .await??;
        ensure!(
            metadata.is_directory,
            "{} is not a directory",
            next.display()
        );
        let routes = self.connections.routes.read().await;
        ensure!(routes.get(&target.id).is_some(), "executor disconnected");
        let mut cwd = target.cwd.write().unwrap();
        ensure!(*cwd == previous, "directory changed concurrently, retry cd");
        *cwd = next.clone();
        Ok(next)
    }
}

/// Resolves `path` against `base` without touching the filesystem: `.` and
/// `..` are folded, and `~` is not expanded because the session server does
/// not know the executor's home directory.
pub(crate) fn resolve(base: &Path, path: &str) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                resolved.push(component);
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn resolves_relative_and_absolute_paths() {
        let base = Path::new("/work/project");
        let cases = [
            ("src/lib.rs", "/work/project/src/lib.rs"),
            ("./src/../README.md", "/work/project/README.md"),
            ("..", "/work"),
            ("../../..", "/"),
            ("/etc/hosts", "/etc/hosts"),
            ("/a/./b/../c", "/a/c"),
        ];
        let resolved: Vec<(&str, PathBuf)> = cases
            .iter()
            .map(|(path, _)| (*path, resolve(base, path)))
            .collect();
        let expected: Vec<(&str, PathBuf)> = cases
            .iter()
            .map(|(path, want)| (*path, PathBuf::from(want)))
            .collect();
        assert_eq!(resolved, expected);
    }
}
