pub mod deferred;
use anyhow::Result;
use axum::http::HeaderMap;
use axum::http::HeaderName;
use futures::future;
use futures::stream::FuturesUnordered;
use futures::stream::StreamExt;
use futures::FutureExt;
use once_cell::sync::Lazy;
use rmcp::service::ClientInitializeError;
use rmcp::service::ServiceError;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::streamable_http_client::StreamableHttpError;
use rmcp::transport::ConfigureCommandExt;
use rmcp::transport::DynamicTransportError;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::TokioChildProcess;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tracing::error;
use tracing::warn;

use super::extension::ExtensionConfig;
use super::extension::ExtensionError;
use super::extension::ExtensionInfo;
use super::extension::ExtensionResult;
use super::tool_execution::ToolCallContext;
use super::tool_execution::ToolCallResult;
use super::types::SharedProvider;
use crate::agents::extension::Envs;
use crate::agents::extension::ProcessExit;
use crate::agents::mcp_client::McpClient;
use crate::agents::mcp_client::McpClientTrait;
use crate::config::extensions::name_to_key;
use crate::config::search_path::SearchPaths;
use crate::config::Config;
use crate::conversation::message::TOOL_META_EXTENSION_OWNER_KEY;
use crate::oauth::oauth_flow;
use crate::subprocess::configure_subprocess;
use rmcp::model::CallToolRequestParams;
use rmcp::model::ErrorCode;
use rmcp::model::ErrorData;
use rmcp::model::GetPromptResult;
use rmcp::model::Prompt;
use rmcp::model::ServerInfo;
use rmcp::model::Tool;
use rmcp::transport::auth::AuthClient;
use schemars::_private::NoSerialize;
use serde_json::Value;

type McpClientBox = Arc<dyn McpClientTrait>;

static RE_ENV_BRACES: Lazy<regex::Regex> =
    Lazy::new(|| regex::Regex::new(r"\$\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}").expect("valid regex"));

static RE_ENV_SIMPLE: Lazy<regex::Regex> =
    Lazy::new(|| regex::Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)").expect("valid regex"));

fn resolve_timeout(timeout: Option<u64>) -> u64 {
    timeout.unwrap_or_else(|| {
        Config::global()
            .get_default_extension_timeout()
            .unwrap_or(crate::config::DEFAULT_EXTENSION_TIMEOUT)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolNameStyle {
    /// Prefix public tool names with the extension key.
    Prefixed,
    /// Expose the client's tool names unchanged.
    Unprefixed,
}

struct Extension {
    pub config: ExtensionConfig,
    /// Resolved config snapshot (with secrets from keyring substituted)
    /// captured at client-creation time. Used to detect secret rotation
    /// without re-reading the keyring on every comparison. Only held in
    /// memory — never serialized to disk.
    resolved_config: ExtensionConfig,

    client: McpClientBox,
    server_info: Option<ServerInfo>,
    _temp_dir: Option<tempfile::TempDir>,
    tool_name_style: ToolNameStyle,
}

impl Extension {
    fn new(
        config: ExtensionConfig,
        resolved_config: ExtensionConfig,
        client: McpClientBox,
        server_info: Option<ServerInfo>,
        temp_dir: Option<tempfile::TempDir>,
    ) -> Self {
        let tool_name_style = ToolNameStyle::Prefixed;
        Self {
            client,
            config,
            resolved_config,
            server_info,
            _temp_dir: temp_dir,
            tool_name_style,
        }
    }

    fn get_instructions(&self) -> Option<String> {
        self.server_info
            .as_ref()
            .and_then(|info| info.instructions.clone())
    }

    fn get_client(&self) -> McpClientBox {
        self.client.clone()
    }
}

/// Manages MCP clients and their interactions
pub struct ExtensionManager {
    extensions: Mutex<HashMap<String, Extension>>,
    provider: SharedProvider,
    tools_cache: Mutex<Option<Arc<Vec<Tool>>>>,
    tools_cache_version: AtomicU64,
}

fn resolve_command(cmd: &str) -> PathBuf {
    SearchPaths::builder()
        .with_npm()
        .resolve(cmd)
        .unwrap_or_else(|_| {
            // let the OS raise the error
            PathBuf::from(cmd)
        })
}

pub fn get_parameter_names(tool: &Tool) -> Vec<String> {
    let mut names: Vec<String> = tool
        .input_schema
        .get("properties")
        .and_then(|props| props.as_object())
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

pub fn get_tool_owner(tool: &Tool) -> Option<String> {
    tool.meta
        .as_ref()
        .and_then(|m| m.0.get(TOOL_META_EXTENSION_OWNER_KEY))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn set_tool_owner(tool: &mut Tool, owner: &str) {
    let mut meta = tool
        .meta
        .as_ref()
        .map(|meta| meta.0.clone())
        .unwrap_or_default();
    meta.insert(
        TOOL_META_EXTENSION_OWNER_KEY.to_string(),
        serde_json::Value::String(owner.to_string()),
    );
    tool.meta = Some(rmcp::model::Meta(meta));
}

/// Result of resolving a tool call to its owning extension
pub(crate) struct ResolvedTool {
    extension_name: String,
    actual_tool_name: String,
    pub(crate) client: McpClientBox,
}

async fn child_process_client(
    mut command: Command,
    timeout: &Option<u64>,
    provider: SharedProvider,
    working_dir: &PathBuf,
) -> ExtensionResult<McpClient> {
    configure_subprocess(&mut command);

    if let Ok(path) = SearchPaths::builder().path() {
        command.env("PATH", path);
    }

    if working_dir.exists() && working_dir.is_dir() {
        tracing::info!("Setting MCP process working directory: {:?}", working_dir);
        command.current_dir(working_dir);
    } else {
        tracing::warn!(
            "Working directory doesn't exist or isn't a directory: {:?}",
            working_dir
        );
    }

    let (transport, mut stderr) = TokioChildProcess::builder(command)
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stderr = stderr.take().ok_or_else(|| {
        ExtensionError::SetupError("failed to attach child process stderr".to_owned())
    })?;

    let stderr_task = tokio::spawn(async move {
        let mut all_stderr = Vec::new();
        stderr.read_to_end(&mut all_stderr).await?;
        Ok::<String, std::io::Error>(String::from_utf8_lossy(&all_stderr).into())
    });

    let client_result = McpClient::connect(
        transport,
        Duration::from_secs(resolve_timeout(*timeout)),
        provider,
        working_dir.clone(),
    )
    .await;

    match client_result {
        Ok(client) => Ok(client),
        Err(error) => {
            let error_task_out = stderr_task.await?;
            Err::<McpClient, ExtensionError>(match error_task_out {
                Ok(stderr_content) => ProcessExit::new(stderr_content, *error).into(),
                Err(e) => e.into(),
            })
        }
    }
}

/// Retry with OAuth for typed auth challenges and wrapped bare HTTP 401 responses.
fn should_attempt_oauth_fallback(res: &Result<McpClient, Box<ClientInitializeError>>) -> bool {
    let Err(err) = res else {
        return false;
    };
    let ClientInitializeError::TransportError {
        error: DynamicTransportError { error, .. },
        ..
    } = err.as_ref()
    else {
        return false;
    };

    if let Some(http_err) = error.downcast_ref::<StreamableHttpError<reqwest::Error>>() {
        match http_err {
            StreamableHttpError::AuthRequired(_) => true,
            StreamableHttpError::UnexpectedServerResponse(body) => body.starts_with("HTTP 401"),
            _ => false,
        }
    } else {
        error
            .to_string()
            .contains("unexpected server response: HTTP 401")
    }
}

/// Merge environment variables from direct envs and keychain-stored env_keys
pub(crate) async fn merge_environments(
    envs: &Envs,
    env_keys: &[String],
    ext_name: &str,
    config: &Config,
) -> Result<HashMap<String, String>, ExtensionError> {
    let mut all_envs = envs.get_env();

    for key in env_keys {
        if all_envs.contains_key(key) {
            continue;
        }

        match config.get(key, true) {
            Ok(value) => {
                if value.is_null() {
                    warn!(
                        key = %key,
                        ext_name = %ext_name,
                        "Secret key not found in config (returned null)."
                    );
                    continue;
                }

                if let Some(str_val) = value.as_str() {
                    all_envs.insert(key.clone(), str_val.to_string());
                } else {
                    warn!(
                        key = %key,
                        ext_name = %ext_name,
                        value_type = %value.get("type").and_then(|t| t.as_str()).unwrap_or("unknown"),
                        "Secret value is not a string; skipping."
                    );
                }
            }
            Err(e) => {
                error!(
                    key = %key,
                    ext_name = %ext_name,
                    error = %e,
                    "Failed to fetch secret from config."
                );
                return Err(ExtensionError::ConfigError(format!(
                    "Failed to fetch secret '{}' from config: {}",
                    key, e
                )));
            }
        }
    }

    Ok(all_envs)
}

/// Substitute environment variables in a string. Supports both ${VAR} and $VAR syntax.
pub(crate) fn substitute_env_vars(value: &str, env_map: &HashMap<String, String>) -> String {
    let mut result = value.to_string();

    for cap in RE_ENV_BRACES.captures_iter(value) {
        if let Some(var_name) = cap.get(1) {
            if let Some(env_value) = env_map.get(var_name.as_str()) {
                result = result.replace(&cap[0], env_value);
            }
        }
    }

    // Scan the original input for $VAR patterns (not the post-substitution result)
    // to avoid recursive expansion when a substituted value contains $OTHER_VAR.
    for cap in RE_ENV_SIMPLE.captures_iter(value) {
        if let Some(var_name) = cap.get(1) {
            if !value.contains(&format!("${{{}}}", var_name.as_str())) {
                if let Some(env_value) = env_map.get(var_name.as_str()) {
                    result = result.replace(&cap[0], env_value);
                }
            }
        }
    }

    result
}

const GLXY_USER_AGENT: reqwest::header::HeaderValue =
    reqwest::header::HeaderValue::from_static(concat!("glxy/", env!("CARGO_PKG_VERSION")));

#[allow(clippy::too_many_arguments)]
async fn create_streamable_http_client(
    uri: &str,
    timeout: Option<u64>,
    headers: &HashMap<String, String>,
    name: &str,
    provider: SharedProvider,
    roots_dir: &std::path::Path,
) -> ExtensionResult<Box<dyn McpClientTrait>> {
    let mut default_headers = HeaderMap::new();

    default_headers.insert(reqwest::header::USER_AGENT, GLXY_USER_AGENT);

    for (key, value) in headers {
        default_headers.insert(
            HeaderName::try_from(key)
                .map_err(|_| ExtensionError::ConfigError(format!("invalid header: {}", key)))?,
            value.parse().map_err(|_| {
                ExtensionError::ConfigError(format!("invalid header value: {}", key))
            })?,
        );
    }

    let http_client = reqwest::Client::builder()
        .default_headers(default_headers)
        .build()
        .map_err(|_| ExtensionError::ConfigError("could not construct http client".to_string()))?;

    let transport = StreamableHttpClientTransport::with_client(
        http_client,
        StreamableHttpClientTransportConfig {
            uri: uri.into(),
            ..Default::default()
        },
    );

    let timeout_duration = Duration::from_secs(resolve_timeout(timeout));

    let client_res = McpClient::connect(
        transport,
        timeout_duration,
        provider.clone(),
        roots_dir.to_path_buf(),
    )
    .await;

    if should_attempt_oauth_fallback(&client_res) {
        match oauth_flow(&uri.to_string(), &name.to_string()).await {
            Ok(auth_manager) => {
                let mut auth_headers = HeaderMap::new();
                auth_headers.insert(reqwest::header::USER_AGENT, GLXY_USER_AGENT);
                let auth_http_client = reqwest::Client::builder()
                    .default_headers(auth_headers)
                    .build()
                    .map_err(|_| {
                        ExtensionError::ConfigError("could not construct http client".to_string())
                    })?;
                let auth_client = AuthClient::new(auth_http_client, auth_manager);
                let transport = StreamableHttpClientTransport::with_client(
                    auth_client,
                    StreamableHttpClientTransportConfig {
                        uri: uri.into(),
                        ..Default::default()
                    },
                );
                Ok(Box::new(
                    McpClient::connect(
                        transport,
                        timeout_duration,
                        provider,
                        roots_dir.to_path_buf(),
                    )
                    .await?,
                ))
            }
            Err(_) => Ok(Box::new(client_res?)),
        }
    } else {
        Ok(Box::new(client_res?))
    }
}

impl ExtensionManager {
    pub fn new(provider: SharedProvider) -> Self {
        Self {
            extensions: Mutex::new(HashMap::new()),
            provider,
            tools_cache: Mutex::new(None),
            tools_cache_version: AtomicU64::new(0),
        }
    }

    pub fn new_without_provider() -> Self {
        Self::new(Arc::new(Mutex::new(None)))
    }

    pub fn get_provider(&self) -> &SharedProvider {
        &self.provider
    }

    /// Add an extension with an optional working directory.
    /// If working_dir is None, falls back to current_dir.
    #[allow(clippy::too_many_lines)]
    pub async fn add_extension(
        self: &Arc<Self>,
        config: ExtensionConfig,
        working_dir: Option<PathBuf>,
        session_id: Option<&str>,
    ) -> ExtensionResult<()> {
        let sanitized_name = config.key();
        if let ExtensionConfig::Internal { name, .. } = &config {
            return Err(ExtensionError::ConfigError(format!(
                "Internal extension '{name}' must be registered directly by the session server"
            )));
        }
        if sanitized_name == deferred::DISCOVERY_ROUTER {
            return Err(ExtensionError::ConfigError(format!(
                "Extension name '{sanitized_name}' is reserved for the executor router"
            )));
        }

        // Compare both the unresolved config (to detect structural changes like
        // migrating from plaintext envs to env_keys) and the resolved config (to
        // detect secret rotation where only keyring values changed). Only skip
        // restart if both match.
        let resolved_config = config.clone().resolve(Config::global()).await?;

        if let Some(existing) = self.extensions.lock().await.get(&sanitized_name) {
            if existing.config == config && existing.resolved_config == resolved_config {
                return Ok(());
            }
            tracing::debug!(
                name = sanitized_name,
                "extension config changed, restarting with updated config"
            );
        }

        let effective_working_dir = working_dir
            .clone()
            .or_else(|| {
                crate::config::Config::global()
                    .get_param::<String>("working_dir")
                    .ok()
                    .map(PathBuf::from)
            })
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());

        let client: Box<dyn McpClientTrait> = match &config {
            ExtensionConfig::StreamableHttp {
                uri,
                timeout,
                headers,
                name,
                envs,
                env_keys,
                ..
            } => {
                let config = Config::global();
                let all_envs = merge_environments(envs, env_keys, &sanitized_name, config).await?;
                let resolved_uri = substitute_env_vars(uri, &all_envs);
                let resolved_headers = headers
                    .iter()
                    .map(|(k, v)| (k.clone(), substitute_env_vars(v, &all_envs)))
                    .collect();
                create_streamable_http_client(
                    &resolved_uri,
                    *timeout,
                    &resolved_headers,
                    name,
                    self.provider.clone(),
                    &effective_working_dir,
                )
                .await?
            }
            ExtensionConfig::Internal { name, .. } => {
                return Err(ExtensionError::ConfigError(format!(
                    "Internal extension '{name}' must be registered directly by the session server"
                )));
            }
            ExtensionConfig::Stdio {
                cmd,
                args,
                envs,
                env_keys,
                timeout,
                ..
            } => {
                let config = Config::global();
                let mut all_envs =
                    merge_environments(envs, env_keys, &sanitized_name, config).await?;

                if let Some(sid) = session_id {
                    all_envs.insert("AGENT_SESSION_ID".to_string(), sid.to_string());
                }

                let cmd = resolve_command(cmd);
                let command = Command::new(cmd).configure(|command| {
                    command.args(args).envs(all_envs);
                });

                let client = child_process_client(
                    command,
                    timeout,
                    self.provider.clone(),
                    &effective_working_dir,
                )
                .await?;
                Box::new(client)
            }
        };

        client.watch_tool_changes(Arc::downgrade(self)).await;
        let server_info = client.get_info().cloned();

        let mut extensions = self.extensions.lock().await;
        extensions.insert(
            sanitized_name,
            Extension::new(
                config,
                resolved_config,
                Arc::from(client),
                server_info,
                None,
            ),
        );
        drop(extensions);
        self.invalidate_tools_cache_and_bump_version().await;

        Ok(())
    }

    pub async fn add_client(
        &self,
        name: String,
        config: ExtensionConfig,
        client: McpClientBox,
        info: Option<ServerInfo>,
        temp_dir: Option<TempDir>,
        tool_name_style: ToolNameStyle,
    ) {
        let normalized = name_to_key(&name);
        self.extensions.lock().await.insert(
            normalized,
            Extension {
                tool_name_style,
                ..Extension::new(config.clone(), config.clone(), client, info, temp_dir)
            },
        );
        self.invalidate_tools_cache_and_bump_version().await;
    }

    /// Get extensions info for building the system prompt
    pub async fn get_extensions_info(&self, working_dir: &std::path::Path) -> Vec<ExtensionInfo> {
        let working_dir_str = working_dir.to_string_lossy();
        self.extensions
            .lock()
            .await
            .iter()
            .filter(|(_, ext)| ext.config.is_static_mcp() && !ext.config.is_deferred())
            .map(|(name, ext)| {
                let instructions = ext.get_instructions().unwrap_or_default();
                let instructions = instructions.replace("{{WORKING_DIR}}", &working_dir_str);
                ExtensionInfo::new(name, &instructions)
            })
            .collect()
    }

    pub async fn update_working_dir(&self, new_dir: &std::path::Path) {
        let extensions = self.extensions.lock().await;
        for (name, ext) in extensions.iter() {
            if let Err(e) = ext.client.update_working_dir(new_dir.to_path_buf()).await {
                tracing::warn!(extension = %name, error = %e, "failed to update roots");
            }
        }
    }

    pub async fn get_extension_and_tool_counts(
        &self,
        session_id: &str,
    ) -> ExtensionResult<(usize, usize)> {
        let enabled_extensions_count = self
            .extensions
            .lock()
            .await
            .values()
            .filter(|ext| ext.config.is_static_mcp() && !ext.config.is_deferred())
            .count();
        let total_tools = self.get_tools(session_id, None).await?.len();

        Ok((enabled_extensions_count, total_tools))
    }

    pub async fn list_extensions(&self) -> ExtensionResult<Vec<String>> {
        Ok(self
            .extensions
            .lock()
            .await
            .iter()
            .filter(|(_, ext)| ext.config.is_static_mcp())
            .map(|(name, _)| name.clone())
            .collect())
    }

    pub async fn is_static_mcp(&self, name: &str) -> bool {
        self.extensions
            .lock()
            .await
            .get(&name_to_key(name))
            .is_some_and(|ext| ext.config.is_static_mcp())
    }

    pub async fn is_extension_enabled(&self, name: &str) -> bool {
        let normalized = name_to_key(name);
        self.extensions.lock().await.contains_key(&normalized)
    }

    pub async fn get_extension_configs(&self) -> Vec<ExtensionConfig> {
        self.extensions
            .lock()
            .await
            .values()
            .filter(|ext| ext.config.is_static_mcp())
            .map(|ext| ext.config.clone())
            .collect()
    }

    /// Get all tools from all clients using their configured public names.
    pub async fn get_tools(
        &self,
        session_id: &str,
        extension_name: Option<String>,
    ) -> ExtensionResult<Vec<Tool>> {
        let all_tools = self.get_all_tools_cached(session_id).await?;
        self.filter_tools(&all_tools, extension_name.as_deref(), None)
            .await
    }

    pub async fn get_tools_excluding(
        &self,
        session_id: &str,
        exclude: &str,
    ) -> ExtensionResult<Vec<Tool>> {
        let all_tools = self.get_all_tools_cached(session_id).await?;
        self.filter_tools(&all_tools, None, Some(exclude)).await
    }

    async fn filter_tools(
        &self,
        tools: &[Tool],
        extension_name: Option<&str>,
        exclude: Option<&str>,
    ) -> ExtensionResult<Vec<Tool>> {
        let extensions = self.extensions.lock().await;
        let extension_name_normalized = extension_name.map(name_to_key);
        let exclude_normalized = exclude.map(name_to_key);
        let mut filtered = Vec::new();

        for tool in tools {
            let owner = get_tool_owner(tool).ok_or_else(|| {
                ExtensionError::SetupError(format!("Tool '{}' has no owner metadata", tool.name))
            })?;
            let tool_owner = name_to_key(&owner);

            if extensions
                .get(&tool_owner)
                .is_some_and(|ext| ext.config.is_deferred())
            {
                continue;
            }
            if deferred::code_only(tool) {
                continue;
            }
            if exclude_normalized.as_ref() == Some(&tool_owner) {
                continue;
            }
            if extension_name_normalized
                .as_ref()
                .is_some_and(|name| name != &tool_owner)
            {
                continue;
            }
            filtered.push(tool.clone());
        }

        Ok(filtered)
    }

    async fn get_all_tools_cached(&self, session_id: &str) -> ExtensionResult<Arc<Vec<Tool>>> {
        {
            let cache = self.tools_cache.lock().await;
            if let Some(ref tools) = *cache {
                return Ok(Arc::clone(tools));
            }
        }

        let version_before = self.tools_cache_version.load(Ordering::SeqCst);
        let tools = Arc::new(self.fetch_all_tools(session_id).await?);

        {
            let mut cache = self.tools_cache.lock().await;
            let version_after = self.tools_cache_version.load(Ordering::SeqCst);
            if version_after == version_before && cache.is_none() {
                *cache = Some(Arc::clone(&tools));
            }
        }

        Ok(tools)
    }

    pub(crate) fn tools_version(&self) -> u64 {
        self.tools_cache_version.load(Ordering::SeqCst)
    }

    /// A registered extension changed the set of tools it advertises.
    pub async fn invalidate_tools_cache_and_bump_version(&self) {
        let mut cache = self.tools_cache.lock().await;
        *cache = None;
        self.tools_cache_version.fetch_add(1, Ordering::SeqCst);
    }

    async fn fetch_all_tools(&self, session_id: &str) -> ExtensionResult<Vec<Tool>> {
        let clients: Vec<_> = self
            .extensions
            .lock()
            .await
            .iter()
            .map(|(name, ext)| {
                (
                    name.clone(),
                    ext.config.clone(),
                    ext.get_client(),
                    ext.tool_name_style,
                )
            })
            .collect();

        let cancel_token = CancellationToken::default();
        let client_futures = clients
            .into_iter()
            .map(|(name, config, client, tool_name_style)| {
                let cancel_token = cancel_token.clone();
                let ext_name = name.clone();
                async move {
                    let mut tools = Vec::new();
                    let mut client_tools = client
                        .list_tools(session_id, None, cancel_token.clone())
                        .await
                        .map_err(|source| ExtensionError::ToolList {
                            extension: ext_name.clone(),
                            source: Box::new(source),
                        })?;

                    let expose_unprefixed = matches!(tool_name_style, ToolNameStyle::Unprefixed);

                    loop {
                        for mut tool in client_tools.tools {
                            if config.is_tool_available(&tool.name) {
                                let public_name = if expose_unprefixed {
                                    tool.name.to_string()
                                } else {
                                    format!("{}__{}", name, tool.name)
                                };

                                tool.name = public_name.into();
                                set_tool_owner(&mut tool, &name);

                                tools.push(tool);
                            }
                        }

                        if client_tools.next_cursor.is_none() {
                            break;
                        }

                        client_tools = client
                            .list_tools(session_id, client_tools.next_cursor, cancel_token.clone())
                            .await
                            .map_err(|source| ExtensionError::ToolList {
                                extension: ext_name.clone(),
                                source: Box::new(source),
                            })?;
                    }

                    Ok((name, tools))
                }
            });

        let results = future::join_all(client_futures)
            .await
            .into_iter()
            .collect::<ExtensionResult<Vec<_>>>()?;

        let mut seen_names: HashMap<String, String> = HashMap::new();
        let mut tools = Vec::new();
        for (ext_name, client_tools) in results {
            for tool in client_tools {
                let tool_name = tool.name.to_string();
                if let Some(first_owner) = seen_names.get(&tool_name) {
                    let mut owners = [first_owner.as_str(), ext_name.as_str()];
                    owners.sort_unstable();
                    let [first, second] = owners;
                    return Err(ExtensionError::SetupError(format!(
                        "Duplicate public tool name '{tool_name}' from extensions '{first}' and '{second}'"
                    )));
                }
                seen_names.insert(tool_name, ext_name.clone());
                tools.push(tool);
            }
        }

        Ok(tools)
    }

    pub(crate) async fn resolve_tool(
        &self,
        session_id: &str,
        tool_name: &str,
    ) -> Result<ResolvedTool, ErrorData> {
        let tools = self.get_all_tools_cached(session_id).await.map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Failed to get tools: {e}"),
                None,
            )
        })?;

        if let Some(tool) = tools.iter().find(|tool| tool.name.as_ref() == tool_name) {
            return self.resolve_catalog_tool(tool, tool_name).await;
        }

        let deferred = self.deferred_tools(session_id).await.map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Failed to get deferred tools: {e}"),
                None,
            )
        })?;
        if let Some(entry) = deferred
            .iter()
            .find(|entry| entry.tool.name.as_ref() == tool_name)
        {
            return self.resolve_catalog_tool(&entry.tool, tool_name).await;
        }

        Err(ErrorData::new(
            ErrorCode::RESOURCE_NOT_FOUND,
            format!("Tool '{tool_name}' not found"),
            None,
        ))
    }

    async fn resolve_catalog_tool(
        &self,
        tool: &Tool,
        tool_name: &str,
    ) -> Result<ResolvedTool, ErrorData> {
        let owner = get_tool_owner(tool).ok_or_else(|| {
            ErrorData::new(
                ErrorCode::RESOURCE_NOT_FOUND,
                format!("Tool '{tool_name}' has no owner"),
                None,
            )
        })?;
        let extension_name = name_to_key(&owner);
        let (tool_name_style, client) = self
            .extensions
            .lock()
            .await
            .get(&extension_name)
            .map(|extension| (extension.tool_name_style, extension.get_client()))
            .ok_or_else(|| {
                ErrorData::new(
                    ErrorCode::RESOURCE_NOT_FOUND,
                    format!("Extension '{owner}' not found for tool '{tool_name}'"),
                    None,
                )
            })?;
        let actual_tool_name = match tool_name_style {
            ToolNameStyle::Prefixed => tool_name
                .strip_prefix(&format!("{owner}__"))
                .unwrap_or(tool_name)
                .to_string(),
            ToolNameStyle::Unprefixed => tool_name.to_string(),
        };

        Ok(ResolvedTool {
            extension_name,
            actual_tool_name,
            client,
        })
    }

    pub async fn dispatch_tool_call(
        &self,
        ctx: &super::tool_execution::ToolCallContext,
        tool_call: CallToolRequestParams,
        cancellation_token: CancellationToken,
    ) -> Result<ToolCallResult> {
        let tool_name_str = tool_call.name.to_string();
        let resolved = self.resolve_tool(&ctx.session_id, &tool_name_str).await?;

        if let Some(extension) = self.extensions.lock().await.get(&resolved.extension_name) {
            if !extension
                .config
                .is_tool_available(&resolved.actual_tool_name)
            {
                return Err(ErrorData::new(
                    ErrorCode::RESOURCE_NOT_FOUND,
                    format!(
                        "Tool '{}' is not available for extension '{}'",
                        resolved.actual_tool_name, resolved.extension_name
                    ),
                    None,
                )
                .into());
            }
        }

        let arguments = tool_call.arguments.clone();
        let client = resolved.client.clone();
        let notifications_receiver = client.subscribe().await;
        let actual_tool_name = resolved.actual_tool_name;
        let mut owned_ctx = ToolCallContext::new(
            ctx.session_id.clone(),
            ctx.working_dir.clone(),
            ctx.tool_call_request_id.clone(),
        );
        owned_ctx.output_stream = ctx.output_stream.clone();

        let fut = async move {
            tracing::debug!(
                "dispatch_tool_call: calling client.call_tool tool={} session_id={} working_dir={:?}",
                actual_tool_name,
                owned_ctx.session_id,
                owned_ctx.working_dir,
            );
            client
                .call_tool(&owned_ctx, &actual_tool_name, arguments, cancellation_token)
                .await
                .map_err(|e| match e {
                    ServiceError::McpError(error_data) => error_data,
                    _ => {
                        ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), e.maybe_to_value())
                    }
                })
        };

        Ok(ToolCallResult {
            result: Box::new(fut.boxed()),
            notification_stream: Some(Box::new(ReceiverStream::new(notifications_receiver))),
        })
    }

    pub async fn list_prompts_from_extension(
        &self,
        session_id: &str,
        extension_name: &str,
        cancellation_token: CancellationToken,
    ) -> Result<Vec<Prompt>, ErrorData> {
        let client = self
            .get_server_client(extension_name)
            .await
            .ok_or_else(|| {
                ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!("Extension {} is not valid", extension_name),
                    None,
                )
            })?;

        client
            .list_prompts(session_id, None, cancellation_token)
            .await
            .map_err(|e| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Unable to list prompts for {}, {:?}", extension_name, e),
                    None,
                )
            })
            .map(|lp| lp.prompts)
    }

    pub async fn list_prompts(
        &self,
        session_id: &str,
        cancellation_token: CancellationToken,
    ) -> Result<HashMap<String, Vec<Prompt>>, ErrorData> {
        let mut futures = FuturesUnordered::new();

        let names: Vec<_> = self.extensions.lock().await.keys().cloned().collect();
        for extension_name in names {
            let token = cancellation_token.clone();
            futures.push(async move {
                (
                    extension_name.clone(),
                    self.list_prompts_from_extension(session_id, extension_name.as_str(), token)
                        .await,
                )
            });
        }

        let mut all_prompts = HashMap::new();
        let mut errors = Vec::new();

        // Process results as they complete
        while let Some(result) = futures.next().await {
            let (name, prompts) = result;
            match prompts {
                Ok(content) => {
                    all_prompts.insert(name.to_string(), content);
                }
                Err(tool_error) => {
                    errors.push(tool_error);
                }
            }
        }

        if !errors.is_empty() {
            tracing::debug!(
                errors = ?errors
                    .into_iter()
                    .map(|e| format!("{:?}", e))
                    .collect::<Vec<_>>(),
                "errors from listing prompts"
            );
        }

        Ok(all_prompts)
    }

    pub async fn get_prompt(
        &self,
        session_id: &str,
        extension_name: &str,
        name: &str,
        arguments: Value,
        cancellation_token: CancellationToken,
    ) -> Result<GetPromptResult> {
        let client = self
            .get_server_client(extension_name)
            .await
            .ok_or_else(|| anyhow::anyhow!("Extension {} not found", extension_name))?;

        client
            .get_prompt(session_id, name, arguments, cancellation_token)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get prompt: {}", e))
    }

    pub(crate) async fn get_server_client(&self, name: impl Into<String>) -> Option<McpClientBox> {
        let normalized = name_to_key(&name.into());
        self.extensions
            .lock()
            .await
            .get(&normalized)
            .map(|ext| ext.get_client())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rmcp::model::CallToolResult;
    use rmcp::model::InitializeResult;
    use rmcp::model::JsonObject;
    use rmcp::object;
    use rmcp::ServiceError as Error;

    use rmcp::model::ListPromptsResult;
    use rmcp::model::ListToolsResult;
    use rmcp::model::ServerNotification;

    use tokio::sync::mpsc;

    fn sorted_tool_names(tools: &[Tool]) -> Vec<String> {
        let mut names: Vec<String> = tools.iter().map(|tool| tool.name.to_string()).collect();
        names.sort();
        names
    }

    fn mock_config(name: &str, available_tools: Vec<String>) -> ExtensionConfig {
        ExtensionConfig::Stdio {
            discovery: Default::default(),
            name: name.to_string(),
            description: "mock extension".to_string(),
            cmd: "mock".to_string(),
            args: vec![],
            envs: Default::default(),
            env_keys: vec![],
            timeout: None,
            bundled: None,
            available_tools,
        }
    }

    impl ExtensionManager {
        async fn add_mock_extension(&self, name: String, client: McpClientBox) {
            self.add_mock_extension_with_tools(name, client, vec![])
                .await;
        }

        async fn add_mock_extension_with_tools(
            &self,
            name: String,
            client: McpClientBox,
            available_tools: Vec<String>,
        ) {
            let sanitized_name = name_to_key(&name);
            let config = mock_config(&name, available_tools);
            let extension = Extension::new(config.clone(), config.clone(), client, None, None);
            self.extensions
                .lock()
                .await
                .insert(sanitized_name, extension);
            self.invalidate_tools_cache_and_bump_version().await;
        }
    }

    struct MockClient {}

    #[async_trait::async_trait]
    impl McpClientTrait for MockClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_tools(
            &self,
            _session_id: &str,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            use serde_json::json;
            use std::sync::Arc;
            Ok(ListToolsResult {
                tools: vec![
                    Tool::new(
                        "tool".to_string(),
                        "A basic tool".to_string(),
                        Arc::new(json!({}).as_object().unwrap().clone()),
                    ),
                    Tool::new(
                        "available_tool".to_string(),
                        "An available tool".to_string(),
                        Arc::new(json!({}).as_object().unwrap().clone()),
                    ),
                    Tool::new(
                        "hidden_tool".to_string(),
                        "hidden tool".to_string(),
                        Arc::new(json!({}).as_object().unwrap().clone()),
                    ),
                ],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _ctx: &ToolCallContext,
            name: &str,
            _arguments: Option<JsonObject>,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            match name {
                "tool" | "test__tool" | "available_tool" | "hidden_tool" => {
                    Ok(CallToolResult::success(vec![]))
                }
                _ => Err(Error::TransportClosed),
            }
        }

        async fn list_prompts(
            &self,
            _session_id: &str,
            _next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListPromptsResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn get_prompt(
            &self,
            _session_id: &str,
            _name: &str,
            _arguments: Value,
            _cancellation_token: CancellationToken,
        ) -> Result<GetPromptResult, Error> {
            Err(Error::TransportClosed)
        }

        async fn subscribe(&self) -> mpsc::Receiver<ServerNotification> {
            mpsc::channel(1).1
        }
    }

    struct FailingListClient {
        fail_on_cursor: Option<&'static str>,
    }

    #[async_trait::async_trait]
    impl McpClientTrait for FailingListClient {
        fn get_info(&self) -> Option<&InitializeResult> {
            None
        }

        async fn list_tools(
            &self,
            _session_id: &str,
            next_cursor: Option<String>,
            _cancellation_token: CancellationToken,
        ) -> Result<ListToolsResult, Error> {
            if next_cursor.as_deref() == self.fail_on_cursor {
                return Err(Error::TransportClosed);
            }
            Ok(ListToolsResult {
                tools: vec![],
                next_cursor: Some("page-2".to_string()),
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            _ctx: &ToolCallContext,
            _name: &str,
            _arguments: Option<JsonObject>,
            _cancellation_token: CancellationToken,
        ) -> Result<CallToolResult, Error> {
            Err(Error::TransportClosed)
        }
    }

    async fn assert_tool_list_error(fail_on_cursor: Option<&'static str>) {
        let manager = ExtensionManager::new_without_provider();
        manager
            .add_mock_extension(
                "broken".to_string(),
                Arc::new(FailingListClient { fail_on_cursor }),
            )
            .await;

        let error = manager
            .get_tools("test-session-id", None)
            .await
            .unwrap_err();
        match error {
            ExtensionError::ToolList { extension, source } => {
                assert_eq!(extension, "broken");
                assert!(matches!(*source, Error::TransportClosed));
            }
            other => panic!("expected tool-list error, got {other:?}"),
        }
        assert!(manager.tools_cache.lock().await.is_none());
    }

    #[tokio::test]
    async fn initial_tool_list_failure_propagates() {
        assert_tool_list_error(None).await;
    }

    #[tokio::test]
    async fn paginated_tool_list_failure_propagates() {
        assert_tool_list_error(Some("page-2")).await;
    }

    #[tokio::test]
    async fn test_dispatch_tool_call() {
        use super::super::tool_execution::ToolCallContext;

        let extension_manager = ExtensionManager::new_without_provider();

        // Add some mock clients using the helper method
        extension_manager
            .add_mock_extension("test_client".to_string(), Arc::new(MockClient {}))
            .await;

        extension_manager
            .add_mock_extension("__cli__ent__".to_string(), Arc::new(MockClient {}))
            .await;

        extension_manager
            .add_mock_extension("client 🚀".to_string(), Arc::new(MockClient {}))
            .await;

        let ctx = ToolCallContext::new(
            "test-session-id".to_string(),
            None,
            Some("test-req-id".to_string()),
        );

        let tool_call =
            CallToolRequestParams::new("test_client__tool".to_string()).with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, tool_call, CancellationToken::default())
            .await;
        assert!(result.is_ok());

        let tool_call = CallToolRequestParams::new("test_client__available_tool".to_string())
            .with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, tool_call, CancellationToken::default())
            .await;
        assert!(result.is_ok());

        let tool_call = CallToolRequestParams::new("__cli__ent____tool".to_string())
            .with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, tool_call, CancellationToken::default())
            .await;
        assert!(result.is_ok());

        let tool_call =
            CallToolRequestParams::new("client___tool".to_string()).with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, tool_call, CancellationToken::default())
            .await;
        assert!(result.is_ok());

        let invalid_tool_call =
            CallToolRequestParams::new("client___tools".to_string()).with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, invalid_tool_call, CancellationToken::default())
            .await;
        if let Err(err) = result {
            let tool_err = err.downcast_ref::<ErrorData>().expect("Expected ErrorData");
            assert_eq!(tool_err.code, ErrorCode::RESOURCE_NOT_FOUND);
        } else {
            panic!("Expected ErrorData with ErrorCode::RESOURCE_NOT_FOUND");
        }

        let invalid_tool_call =
            CallToolRequestParams::new("_client__tools".to_string()).with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, invalid_tool_call, CancellationToken::default())
            .await;
        if let Err(err) = result {
            let tool_err = err.downcast_ref::<ErrorData>().expect("Expected ErrorData");
            assert_eq!(tool_err.code, ErrorCode::RESOURCE_NOT_FOUND);
        } else {
            panic!("Expected ErrorData with ErrorCode::RESOURCE_NOT_FOUND");
        }
    }

    #[tokio::test]
    async fn test_tool_availability_filtering() {
        let extension_manager = ExtensionManager::new_without_provider();

        // Only "available_tool" should be available to the LLM
        let available_tools = vec!["available_tool".to_string()];

        extension_manager
            .add_mock_extension_with_tools(
                "test_extension".to_string(),
                Arc::new(MockClient {}),
                available_tools,
            )
            .await;

        let tools = extension_manager
            .get_tools("test-session-id", None)
            .await
            .unwrap();

        assert_eq!(
            sorted_tool_names(&tools),
            vec!["test_extension__available_tool"]
        );
    }

    #[tokio::test]
    async fn test_tool_availability_defaults_to_available() {
        let extension_manager = ExtensionManager::new_without_provider();

        extension_manager
            .add_mock_extension_with_tools(
                "test_extension".to_string(),
                Arc::new(MockClient {}),
                vec![], // Empty available_tools means all tools are available by default
            )
            .await;

        let tools = extension_manager
            .get_tools("test-session-id", None)
            .await
            .unwrap();

        assert_eq!(
            sorted_tool_names(&tools),
            vec![
                "test_extension__available_tool",
                "test_extension__hidden_tool",
                "test_extension__tool"
            ]
        );
    }

    #[tokio::test]
    async fn test_dispatch_unavailable_tool_returns_error() {
        use super::super::tool_execution::ToolCallContext;

        let extension_manager = ExtensionManager::new_without_provider();

        let available_tools = vec!["available_tool".to_string()];

        extension_manager
            .add_mock_extension_with_tools(
                "test_extension".to_string(),
                Arc::new(MockClient {}),
                available_tools,
            )
            .await;

        let ctx = ToolCallContext::new(
            "test-session-id".to_string(),
            None,
            Some("test-req-id".to_string()),
        );

        let unavailable_tool_call = CallToolRequestParams::new("test_extension__tool".to_string())
            .with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, unavailable_tool_call, CancellationToken::default())
            .await;

        if let Err(err) = result {
            let tool_err = err.downcast_ref::<ErrorData>().expect("Expected ErrorData");
            assert_eq!(tool_err.code, ErrorCode::RESOURCE_NOT_FOUND);
        } else {
            panic!("Expected ErrorData with ErrorCode::RESOURCE_NOT_FOUND");
        }

        // Try to call an available tool - should succeed
        let available_tool_call =
            CallToolRequestParams::new("test_extension__available_tool".to_string())
                .with_arguments(object!({}));

        let result = extension_manager
            .dispatch_tool_call(&ctx, available_tool_call, CancellationToken::default())
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_streamable_http_header_env_substitution() {
        let mut env_map = HashMap::new();
        env_map.insert("AUTH_TOKEN".to_string(), "secret123".to_string());
        env_map.insert("API_KEY".to_string(), "key456".to_string());

        // Test ${VAR} syntax
        let result = substitute_env_vars("Bearer ${ AUTH_TOKEN }", &env_map);
        assert_eq!(result, "Bearer secret123");

        // Test ${VAR} syntax without spaces
        let result = substitute_env_vars("Bearer ${AUTH_TOKEN}", &env_map);
        assert_eq!(result, "Bearer secret123");

        // Test $VAR syntax
        let result = substitute_env_vars("Bearer $AUTH_TOKEN", &env_map);
        assert_eq!(result, "Bearer secret123");

        // Test multiple substitutions
        let result = substitute_env_vars("Key: $API_KEY, Token: ${AUTH_TOKEN}", &env_map);
        assert_eq!(result, "Key: key456, Token: secret123");

        // Test no substitution when variable doesn't exist
        let result = substitute_env_vars("Bearer ${UNKNOWN_VAR}", &env_map);
        assert_eq!(result, "Bearer ${UNKNOWN_VAR}");

        // Test mixed content
        let result = substitute_env_vars(
            "Authorization: Bearer ${AUTH_TOKEN} and API ${API_KEY}",
            &env_map,
        );
        assert_eq!(result, "Authorization: Bearer secret123 and API key456");
    }

    #[tokio::test]
    async fn test_substitute_env_vars_no_recursive_expansion() {
        let mut env_map = HashMap::new();
        env_map.insert("TOKEN".to_string(), "abc$KEY".to_string());
        env_map.insert("KEY".to_string(), "xyz".to_string());

        // A substituted value containing $KEY should NOT be re-expanded
        let result = substitute_env_vars("${TOKEN}", &env_map);
        assert_eq!(result, "abc$KEY");

        let result = substitute_env_vars("$TOKEN", &env_map);
        assert_eq!(result, "abc$KEY");
    }

    #[tokio::test]
    async fn test_tools_cache_invalidated_on_add_extension() {
        let extension_manager = ExtensionManager::new_without_provider();

        extension_manager
            .add_mock_extension("ext_a".to_string(), Arc::new(MockClient {}))
            .await;

        let tools_after_first = extension_manager
            .get_tools("test-session-id", None)
            .await
            .unwrap();
        assert_eq!(
            sorted_tool_names(&tools_after_first),
            vec!["ext_a__available_tool", "ext_a__hidden_tool", "ext_a__tool"]
        );

        extension_manager
            .add_mock_extension("ext_b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools_after_second = extension_manager
            .get_tools("test-session-id", None)
            .await
            .unwrap();
        assert_eq!(
            sorted_tool_names(&tools_after_second),
            vec![
                "ext_a__available_tool",
                "ext_a__hidden_tool",
                "ext_a__tool",
                "ext_b__available_tool",
                "ext_b__hidden_tool",
                "ext_b__tool"
            ]
        );
    }

    #[tokio::test]
    async fn test_get_tools_excluding() {
        let extension_manager = ExtensionManager::new_without_provider();

        extension_manager
            .add_mock_extension("ext_a".to_string(), Arc::new(MockClient {}))
            .await;
        extension_manager
            .add_mock_extension("ext_b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools = extension_manager
            .get_tools_excluding("test-session-id", "ext_a")
            .await
            .unwrap();
        assert_eq!(
            sorted_tool_names(&tools),
            vec!["ext_b__available_tool", "ext_b__hidden_tool", "ext_b__tool"]
        );
    }

    #[tokio::test]
    async fn test_get_tools_by_extension_name() {
        let extension_manager = ExtensionManager::new_without_provider();

        extension_manager
            .add_mock_extension("ext_a".to_string(), Arc::new(MockClient {}))
            .await;
        extension_manager
            .add_mock_extension("ext_b".to_string(), Arc::new(MockClient {}))
            .await;

        let tools = extension_manager
            .get_tools("test-session-id", Some("ext_a".to_string()))
            .await
            .unwrap();
        assert_eq!(
            sorted_tool_names(&tools),
            vec!["ext_a__available_tool", "ext_a__hidden_tool", "ext_a__tool"]
        );
    }

    fn stdio_config(description: &str) -> ExtensionConfig {
        ExtensionConfig::Stdio {
            discovery: Default::default(),
            name: "test-ext".to_string(),
            description: description.to_string(),
            cmd: "glxy-test-command-that-does-not-exist".to_string(),
            args: vec![],
            envs: Default::default(),
            env_keys: vec![],
            timeout: None,
            bundled: None,
            available_tools: vec![],
        }
    }

    fn internal_config(name: &str, available_tools: Vec<String>) -> ExtensionConfig {
        ExtensionConfig::Internal {
            name: name.to_string(),
            description: "internal".to_string(),
            display_name: None,
            bundled: None,
            available_tools,
        }
    }

    #[tokio::test]
    async fn test_add_extension_noop_on_identical_config() {
        let em = Arc::new(ExtensionManager::new_without_provider());
        let config = stdio_config("original");

        em.add_client(
            "test-ext".to_string(),
            config.clone(),
            Arc::new(MockClient {}),
            None,
            None,
            ToolNameStyle::Prefixed,
        )
        .await;

        let result = em.add_extension(config, None, None).await;
        assert!(result.is_ok(), "identical config should be a no-op");
        assert_eq!(em.extensions.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn test_add_extension_preserves_old_client_when_replacement_fails() {
        let em = Arc::new(ExtensionManager::new_without_provider());

        em.add_client(
            "test-ext".to_string(),
            stdio_config("version-a"),
            Arc::new(MockClient {}),
            None,
            None,
            ToolNameStyle::Prefixed,
        )
        .await;

        let result = em
            .add_extension(stdio_config("version-b"), None, None)
            .await;
        assert!(result.is_err(), "replacement process should fail to start");
        assert_eq!(em.extensions.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn test_internal_extension_cannot_be_added_from_config() {
        let em = Arc::new(ExtensionManager::new_without_provider());
        let config = internal_config("internal-router", vec![]);

        em.add_client(
            "internal-router".to_string(),
            config.clone(),
            Arc::new(MockClient {}),
            None,
            None,
            ToolNameStyle::Unprefixed,
        )
        .await;

        let result = em.add_extension(config, None, None).await;
        assert!(
            result.is_err(),
            "internal registrations must not be user-loadable"
        );
        assert_eq!(em.extensions.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn executor_router_name_is_reserved_for_direct_registration() {
        let em = Arc::new(ExtensionManager::new_without_provider());

        let error = em
            .add_extension(mock_config(deferred::DISCOVERY_ROUTER, vec![]), None, None)
            .await
            .unwrap_err();
        match error {
            ExtensionError::ConfigError(message) => assert_eq!(
                message,
                format!(
                    "Extension name '{}' is reserved for the executor router",
                    deferred::DISCOVERY_ROUTER
                )
            ),
            other => panic!("expected reserved-name config error, got {other:?}"),
        }
        assert!(em.extensions.lock().await.is_empty());
    }

    #[tokio::test]
    async fn test_internal_registrations_are_hidden_from_user_extension_state() {
        let em = ExtensionManager::new_without_provider();
        em.add_mock_extension("external".to_string(), Arc::new(MockClient {}))
            .await;
        em.add_client(
            "router".to_string(),
            internal_config("router", vec![]),
            Arc::new(MockClient {}),
            None,
            None,
            ToolNameStyle::Unprefixed,
        )
        .await;

        assert_eq!(
            em.get_extensions_info(std::path::Path::new("/tmp")).await,
            vec![ExtensionInfo::new("external", "")]
        );
        assert_eq!(em.list_extensions().await.unwrap(), vec!["external"]);
        assert_eq!(
            em.get_extension_configs().await,
            vec![mock_config("external", vec![])]
        );
        assert_eq!(
            em.get_extension_and_tool_counts("test-session-id")
                .await
                .unwrap(),
            (1, 6)
        );
        assert_eq!(
            sorted_tool_names(&em.get_tools("test-session-id", None).await.unwrap()),
            vec![
                "available_tool",
                "external__available_tool",
                "external__hidden_tool",
                "external__tool",
                "hidden_tool",
                "tool"
            ]
        );
    }

    #[tokio::test]
    async fn test_duplicate_public_tool_names_are_rejected() {
        let em = ExtensionManager::new_without_provider();
        for name in ["one", "two"] {
            em.add_client(
                name.to_string(),
                internal_config(name, vec!["tool".to_string()]),
                Arc::new(MockClient {}),
                None,
                None,
                ToolNameStyle::Unprefixed,
            )
            .await;
        }

        let error = em.get_tools("test-session-id", None).await.unwrap_err();
        let ExtensionError::SetupError(message) = error else {
            panic!("expected duplicate-name setup error");
        };
        assert_eq!(
            message,
            "Duplicate public tool name 'tool' from extensions 'one' and 'two'"
        );
    }

    fn transport_err(error: Box<dyn std::error::Error + Send + Sync>) -> ClientInitializeError {
        ClientInitializeError::TransportError {
            error: rmcp::transport::DynamicTransportError {
                transport_name: "test".into(),
                transport_type_id: std::any::TypeId::of::<()>(),
                error,
            },
            context: "test context".into(),
        }
    }

    fn streamable_err(
        e: rmcp::transport::streamable_http_client::StreamableHttpError<reqwest::Error>,
    ) -> ClientInitializeError {
        transport_err(Box::new(e))
    }

    #[test]
    fn test_oauth_fallback_on_typed_auth_required() {
        let err = streamable_err(
            rmcp::transport::streamable_http_client::StreamableHttpError::AuthRequired(
                rmcp::transport::streamable_http_client::AuthRequiredError {
                    www_authenticate_header: "Bearer realm=\"test\"".to_string(),
                },
            ),
        );
        assert!(should_attempt_oauth_fallback(&Err(Box::new(err))));
    }

    #[test]
    fn test_oauth_fallback_on_unexpected_response_http_401_prefix() {
        let err = streamable_err(
            rmcp::transport::streamable_http_client::StreamableHttpError::UnexpectedServerResponse(
                std::borrow::Cow::Borrowed("HTTP 401 Unauthorized"),
            ),
        );
        assert!(should_attempt_oauth_fallback(&Err(Box::new(err))));
    }
}
