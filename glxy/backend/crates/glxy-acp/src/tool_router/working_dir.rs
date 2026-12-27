//! Working directories of a session's executors.
//!
//! Every executor starts in the session's working directory. The `cwd` tool
//! moves one executor to another directory for the rest of the session. Shell
//! commands run there, and relative tool paths resolve against it.

use std::collections::BTreeMap;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use tokio::sync::Mutex;

#[derive(Default)]
pub(crate) struct WorkingDirs {
    /// Directories set with the `cwd` tool, keyed by executor name.
    changed: Mutex<BTreeMap<String, PathBuf>>,
}

impl WorkingDirs {
    /// The working directory of `executor`, which is the session's unless
    /// the `cwd` tool changed it.
    pub(crate) async fn get(
        &self,
        executor: &str,
        session_dir: Option<&Path>,
    ) -> Result<PathBuf, String> {
        if let Some(dir) = self.changed.lock().await.get(executor) {
            return Ok(dir.clone());
        }
        session_dir
            .map(Path::to_path_buf)
            .ok_or_else(|| "the session has no working directory".to_string())
    }

    pub(crate) async fn remove(&self, ids: &[String]) {
        self.changed.lock().await.retain(|id, _| !ids.contains(id));
    }

    pub(crate) async fn set(&self, executor: &str, dir: PathBuf) {
        self.changed.lock().await.insert(executor.to_string(), dir);
    }

    /// Lines for the per-turn info message, or `None` while every executor
    /// is in the session's working directory.
    pub(crate) async fn describe(&self) -> Option<String> {
        let changed = self.changed.lock().await;
        if changed.is_empty() {
            return None;
        }
        let lines: Vec<String> = changed
            .iter()
            .map(|(executor, dir)| {
                format!(
                    "Executor `{executor}` working directory: {} (shell commands and relative paths use it)",
                    dir.display()
                )
            })
            .collect();
        Some(lines.join("\n"))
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

    #[tokio::test]
    async fn executors_start_in_the_session_directory() {
        let dirs = WorkingDirs::default();
        let session = Path::new("/session");
        dirs.set("container", PathBuf::from("/workspace")).await;

        let actual = (
            dirs.get("local", Some(session)).await,
            dirs.get("container", Some(session)).await,
            dirs.get("local", None).await,
        );
        assert_eq!(
            actual,
            (
                Ok(PathBuf::from("/session")),
                Ok(PathBuf::from("/workspace")),
                Err("the session has no working directory".to_string()),
            )
        );
        assert_eq!(
            dirs.describe().await,
            Some(
                "Executor `container` working directory: /workspace (shell commands and relative paths use it)"
                    .to_string()
            )
        );
    }
}
