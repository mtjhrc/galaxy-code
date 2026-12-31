use std::sync::Arc;

use galaxy_code_utils_absolute_path::AbsolutePathBuf;

use super::backend::AcpFsBackend;
use super::backend::ToolBackend;
use super::backend::ToolBackendError;

/// A single mount mapping between host (ACP frontend) and executor path namespaces.
pub(crate) struct Mount {
    /// Path prefix as seen inside the executor (container side).
    pub(crate) container_prefix: AbsolutePathBuf,
    /// Corresponding prefix on the host (ACP frontend side).
    pub(crate) host_prefix: AbsolutePathBuf,
}

/// Decides whether a given file path should go to the executor directly or
/// try the ACP frontend first (with fallback to the executor).
///
/// Mount syntax: `"host_path:container_path"` (podman-style). If only one
/// path is given the same path is used on both sides.
pub(crate) struct FsRouter {
    /// ACP frontend backend. `None` if no ACP client or no mounts configured.
    pub(crate) acp: Option<Arc<AcpFsBackend>>,
    /// Mount mappings for ACP fallback, ordered (longest prefix wins).
    pub(crate) mounts: Vec<Mount>,
}

pub(crate) enum FsResolution {
    /// Path is not covered by any mount — go directly to executor.
    Executor,
    /// Path is covered by a mount — try ACP first, fall back to executor.
    AcpWithFallback {
        /// Path remapped to host namespace for ACP.
        acp_path: AbsolutePathBuf,
        /// Original path in executor namespace (for fallback).
        executor_path: AbsolutePathBuf,
    },
}

impl FsRouter {
    /// Create an `FsRouter` with no ACP backend (all paths → executor).
    pub(crate) fn executor_only() -> Self {
        Self {
            acp: None,
            mounts: Vec::new(),
        }
    }

    /// Resolve routing for a path in the executor's namespace.
    /// Longest-prefix match wins (same as Linux mount table).
    ///
    /// Returns `AcpWithFallback` when a mount covers the path. Returns `Executor`
    /// when no mount matches or there are no mounts. The actual decision of
    /// whether to use ACP (based on `self.acp`) is made by `fs_read`/`fs_write`.
    pub(crate) fn resolve(&self, path: &AbsolutePathBuf) -> FsResolution {
        if self.mounts.is_empty() {
            return FsResolution::Executor;
        }

        // Find the longest container_prefix that is a prefix of `path`.
        let best = self
            .mounts
            .iter()
            .filter(|m| is_path_prefix(m.container_prefix.as_path(), path.as_path()))
            .max_by_key(|m| m.container_prefix.as_path().components().count());

        match best {
            None => FsResolution::Executor,
            Some(mount) => {
                let stripped = path
                    .as_path()
                    .strip_prefix(mount.container_prefix.as_path())
                    .expect("prefix was just verified above");
                let acp_path_buf = mount.host_prefix.as_path().join(stripped);
                let acp_path = AbsolutePathBuf::from_absolute_path(acp_path_buf)
                    .expect("host_prefix is absolute; joining a relative suffix stays absolute");
                FsResolution::AcpWithFallback {
                    acp_path,
                    executor_path: path.clone(),
                }
            }
        }
    }

    /// Perform a filesystem read, routing through ACP or executor as appropriate.
    pub(crate) async fn fs_read(
        &self,
        executor_backend: &dyn ToolBackend,
        path: &AbsolutePathBuf,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<String, ToolBackendError> {
        match self.resolve(path) {
            FsResolution::Executor => executor_backend.fs_read(path, line, limit).await,
            FsResolution::AcpWithFallback {
                acp_path,
                executor_path,
            } => match self
                .acp
                .as_ref()
                .filter(|acp| acp.cx.fs().is_some_and(|fs| fs.read_text_file))
            {
                None => executor_backend.fs_read(&executor_path, line, limit).await,
                Some(acp) => match acp.fs_read(&acp_path, line, limit).await {
                    Ok(content) => Ok(content),
                    Err(_) => executor_backend.fs_read(&executor_path, line, limit).await,
                },
            },
        }
    }

    /// Perform a filesystem write, routing through ACP or executor as appropriate.
    pub(crate) async fn fs_write(
        &self,
        executor_backend: &dyn ToolBackend,
        path: &AbsolutePathBuf,
        content: String,
    ) -> Result<(), ToolBackendError> {
        match self.resolve(path) {
            FsResolution::Executor => executor_backend.fs_write(path, content).await,
            FsResolution::AcpWithFallback {
                acp_path,
                executor_path,
            } => match self
                .acp
                .as_ref()
                .filter(|acp| acp.cx.fs().is_some_and(|fs| fs.write_text_file))
            {
                None => executor_backend.fs_write(&executor_path, content).await,
                Some(acp) => match acp.fs_write(&acp_path, content.clone()).await {
                    Ok(()) => Ok(()),
                    Err(_) => executor_backend.fs_write(&executor_path, content).await,
                },
            },
        }
    }
}

fn is_path_prefix(prefix: &std::path::Path, path: &std::path::Path) -> bool {
    path.starts_with(prefix)
}

/// Parse a mount spec string in `"host_path:container_path"` or `"path"` format.
///
/// Returns `None` if either path component cannot be resolved to an absolute path.
pub(crate) fn parse_mount(spec: &str) -> Option<Mount> {
    let (host, container) = if let Some((h, c)) = spec.split_once(':') {
        (h, c)
    } else {
        (spec, spec)
    };

    let host_prefix = AbsolutePathBuf::from_absolute_path(std::path::Path::new(host)).ok()?;
    let container_prefix =
        AbsolutePathBuf::from_absolute_path(std::path::Path::new(container)).ok()?;

    Some(Mount {
        container_prefix,
        host_prefix,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn abs(path: &str) -> AbsolutePathBuf {
        AbsolutePathBuf::from_absolute_path(std::path::Path::new(path))
            .expect("test path must be absolute")
    }

    fn router_with_mounts(mounts: Vec<(&str, &str)>) -> FsRouter {
        FsRouter {
            acp: None, // routing tests don't need a real ACP backend
            mounts: mounts
                .into_iter()
                .map(|(host, container)| Mount {
                    host_prefix: abs(host),
                    container_prefix: abs(container),
                })
                .collect(),
        }
    }

    #[test]
    fn no_acp_always_executor() {
        let router = FsRouter::executor_only();
        assert!(matches!(
            router.resolve(&abs("/any/path")),
            FsResolution::Executor
        ));
    }

    #[test]
    fn no_mounts_always_executor() {
        let router = FsRouter {
            acp: None,
            mounts: Vec::new(),
        };
        assert!(matches!(
            router.resolve(&abs("/any/path")),
            FsResolution::Executor
        ));
    }

    #[test]
    fn path_not_covered_by_any_mount_goes_to_executor() {
        let router = router_with_mounts(vec![("/host/project", "/workspace")]);
        assert!(matches!(
            router.resolve(&abs("/other/path/file.txt")),
            FsResolution::Executor
        ));
    }

    #[test]
    fn path_covered_by_mount_remaps_correctly() {
        let router = router_with_mounts(vec![("/home/user/project", "/workspace")]);
        match router.resolve(&abs("/workspace/src/main.rs")) {
            FsResolution::AcpWithFallback {
                acp_path,
                executor_path,
            } => {
                assert_eq!(
                    acp_path.as_path(),
                    std::path::Path::new("/home/user/project/src/main.rs")
                );
                assert_eq!(
                    executor_path.as_path(),
                    std::path::Path::new("/workspace/src/main.rs")
                );
            }
            FsResolution::Executor => panic!("expected AcpWithFallback"),
        }
    }

    #[test]
    fn longest_prefix_wins() {
        let router = router_with_mounts(vec![
            ("/host/short", "/workspace"),
            ("/host/long", "/workspace/sub"),
        ]);
        match router.resolve(&abs("/workspace/sub/file.rs")) {
            FsResolution::AcpWithFallback { acp_path, .. } => {
                assert_eq!(
                    acp_path.as_path(),
                    std::path::Path::new("/host/long/file.rs")
                );
            }
            FsResolution::Executor => panic!("expected AcpWithFallback"),
        }
    }

    #[test]
    fn single_path_mount_identity_remap() {
        let router = router_with_mounts(vec![("/home/user/project", "/home/user/project")]);
        match router.resolve(&abs("/home/user/project/README.md")) {
            FsResolution::AcpWithFallback {
                acp_path,
                executor_path,
            } => {
                assert_eq!(acp_path, executor_path);
            }
            FsResolution::Executor => panic!("expected AcpWithFallback"),
        }
    }

    #[test]
    fn parse_mount_colon_syntax() {
        let m = parse_mount("/host/path:/container/path").expect("should parse");
        assert_eq!(m.host_prefix.as_path(), std::path::Path::new("/host/path"));
        assert_eq!(
            m.container_prefix.as_path(),
            std::path::Path::new("/container/path")
        );
    }

    #[test]
    fn parse_mount_single_path() {
        let m = parse_mount("/shared/path").expect("should parse");
        assert_eq!(
            m.host_prefix.as_path(),
            std::path::Path::new("/shared/path")
        );
        assert_eq!(
            m.container_prefix.as_path(),
            std::path::Path::new("/shared/path")
        );
    }
}
