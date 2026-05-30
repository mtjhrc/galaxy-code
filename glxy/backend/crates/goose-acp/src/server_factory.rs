use anyhow::Result;
use std::sync::Arc;
use tracing::info;
use tracing::warn;

use crate::server::AcpProviderFactory;
use crate::server::GooseAcpAgent;
use crate::tool_router::config::build_registry;
use crate::tool_router::config::load_executors_config;

pub struct AcpServerFactoryConfig {
    pub data_dir: std::path::PathBuf,
    pub config_dir: std::path::PathBuf,
    /// Path to `executors.toml`. `None` = no executors, chat-only mode.
    pub executors_config_path: Option<std::path::PathBuf>,
}

pub struct AcpServer {
    config: AcpServerFactoryConfig,
}

impl AcpServer {
    pub fn new(config: AcpServerFactoryConfig) -> Self {
        Self { config }
    }

    pub async fn create_agent(&self) -> Result<Arc<GooseAcpAgent>> {
        let config_path = self
            .config
            .config_dir
            .join(goose::config::base::CONFIG_YAML_NAME);
        let config = goose::config::Config::new(&config_path, "goose")?;

        let goose_mode = config
            .get_goose_mode()
            .unwrap_or(goose::config::GooseMode::Auto);
        let disable_session_naming = config.get_goose_disable_session_naming().unwrap_or(false);

        let provider_factory: AcpProviderFactory =
            Arc::new(move |provider_name, model_config, extensions| {
                Box::pin(async move {
                    goose::providers::create(&provider_name, model_config, extensions).await
                })
            });

        // Load executor connections from config file. No ACP backend at this point —
        // that is per-session and created in spawn_agent_setup.
        let executor_registry = match &self.config.executors_config_path {
            None => {
                info!("no executors config; starting in chat-only mode");
                crate::tool_router::registry::ExecutorRegistry::new()
            }
            Some(path) => match load_executors_config(path) {
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "failed to load executors config; starting with no executors");
                    crate::tool_router::registry::ExecutorRegistry::new()
                }
                Ok(executors_config) => match build_registry(&executors_config, None).await {
                    Err(e) => {
                        warn!(error = %e, "failed to connect to executor(s); starting with no executors");
                        crate::tool_router::registry::ExecutorRegistry::new()
                    }
                    Ok(registry) => {
                        info!(
                            count = executors_config.executor.len(),
                            "executor(s) connected"
                        );
                        registry
                    }
                },
            },
        };
        let executor_registry = Arc::new(tokio::sync::RwLock::new(executor_registry));

        let agent = GooseAcpAgent::new(
            provider_factory,
            self.config.data_dir.clone(),
            self.config.config_dir.clone(),
            goose_mode,
            disable_session_naming,
            executor_registry,
        )
        .await?;
        info!("created ACP agent");

        Ok(Arc::new(agent))
    }
}
