use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::ExecServerError;
use galaxy_code_executor_client::UnixExecServerConnectArgs;
use serde::Deserialize;

use super::backend::AcpFsBackend;
use super::fs_router::parse_mount;
use super::fs_router::FsRouter;
use super::fs_router::Mount;
use super::registry::ExecutorHandle;
use super::registry::ExecutorRegistry;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_INITIALIZE_TIMEOUT: Duration = Duration::from_secs(10);

/// Top-level structure for `executors.toml`.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct ExecutorsConfig {
    #[serde(default)]
    pub executor: Vec<ExecutorDef>,
}

/// A single executor entry in `executors.toml`.
#[derive(Debug, Deserialize)]
pub(crate) struct ExecutorDef {
    #[serde(default)]
    pub permission: glxy_sdk::custom_requests::ExecutorPermission,
    pub name: String,
    /// URI of the executor socket. Supported schemes:
    /// - `unixstream:///path/to/socket`
    pub uri: String,
    /// Mount mappings in `"host_path:container_path"` or `"path"` syntax.
    #[serde(default)]
    pub mounts: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ConfigError {
    #[error("failed to read executors config: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse executors config: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("unsupported executor URI scheme: `{0}` (supported: unix:// and unixstream://)")]
    UnsupportedScheme(String),
    #[error("invalid mount `{mount}` in executor `{name}`: {reason}")]
    InvalidMount {
        name: String,
        mount: String,
        reason: String,
    },
    #[error("failed to connect to executor `{name}`: {source}")]
    Connect {
        name: String,
        #[source]
        source: ExecServerError,
    },
}

/// Load and parse an `executors.toml` file.
///
/// Returns an empty config if the file does not exist.
pub(crate) fn load_executors_config(
    path: &std::path::Path,
) -> Result<ExecutorsConfig, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(toml::from_str(&content)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ExecutorsConfig::default()),
        Err(e) => Err(ConfigError::Io(e)),
    }
}

/// Parse the two Unix URI forms accepted by the CLI and executor config.
pub(super) fn unix_args(uri: &str) -> Result<UnixExecServerConnectArgs, ConfigError> {
    let socket_path = uri
        .strip_prefix("unixstream://")
        .or_else(|| uri.strip_prefix("unix://"))
        .map(PathBuf::from)
        .ok_or_else(|| ConfigError::UnsupportedScheme(uri.to_owned()))?;

    Ok(UnixExecServerConnectArgs {
        socket_path,
        client_name: "session-server".to_string(),
        connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        initialize_timeout: DEFAULT_INITIALIZE_TIMEOUT,
    })
}

pub(crate) async fn connect_executor(def: &ExecutorDef) -> Result<ExecServerClient, ConfigError> {
    ExecServerClient::connect_unix(unix_args(&def.uri)?)
        .await
        .map_err(|source| ConfigError::Connect {
            name: def.name.clone(),
            source,
        })
}

/// Build an `ExecutorRegistry` from a parsed config.
///
/// `acp` is `None` at startup (it's per-session); mount routing without ACP
/// falls through to the executor directly.
pub(crate) async fn build_registry(
    config: &ExecutorsConfig,
    acp: Option<Arc<AcpFsBackend>>,
) -> Result<ExecutorRegistry, ConfigError> {
    let mut registry = ExecutorRegistry::new();
    for def in &config.executor {
        let client = connect_executor(def).await?;
        let mounts = def
            .mounts
            .iter()
            .map(|s| {
                parse_mount(s).ok_or_else(|| ConfigError::InvalidMount {
                    name: def.name.clone(),
                    mount: s.clone(),
                    reason: "path components must be absolute".to_string(),
                })
            })
            .collect::<Result<Vec<Mount>, ConfigError>>()?;
        let fs_router = FsRouter {
            acp: acp.clone(),
            mounts,
        };
        registry.add(ExecutorHandle {
            permission: def.permission,
            name: def.name.clone(),
            uri: def.uri.clone(),
            client,
            fs_router,
        });
    }
    Ok(registry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glxy_sdk::custom_requests::ExecutorPermission;
    use pretty_assertions::assert_eq;

    #[test]
    fn permission_is_per_executor_and_defaults_to_ask() {
        let config: ExecutorsConfig = toml::from_str(
            r#"
[[executor]]
name="host"
uri="unix:///host"
[[executor]]
name="guest"
uri="unix:///guest"
permission="allow"
"#,
        )
        .unwrap();
        assert_eq!(
            config
                .executor
                .iter()
                .map(|t| t.permission)
                .collect::<Vec<_>>(),
            [ExecutorPermission::Ask, ExecutorPermission::Allow]
        );
        assert!(toml::from_str::<ExecutorDef>(
            "name='test'\nuri='unix:///test'\npermission='unknown'"
        )
        .is_err());
    }
}
