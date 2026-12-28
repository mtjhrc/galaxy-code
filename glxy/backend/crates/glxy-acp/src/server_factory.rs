use anyhow::Result;
use std::sync::Arc;
use tracing::info;

use crate::server::AcpProviderFactory;
use crate::server::GlxyAcpAgent;

pub struct AcpServerFactoryConfig {
    pub data_dir: std::path::PathBuf,
    pub config_dir: std::path::PathBuf,
}

pub struct AcpServer {
    config: AcpServerFactoryConfig,
}

impl AcpServer {
    pub fn new(config: AcpServerFactoryConfig) -> Self {
        Self { config }
    }

    pub async fn create_agent(&self) -> Result<Arc<GlxyAcpAgent>> {
        let config_path = self
            .config
            .config_dir
            .join(glxy::config::base::BACKEND_CONFIG_FILE);
        let config = glxy::config::Config::new(&config_path, "glxy")?;

        config.load()?;
        let disable_session_naming = config.get_glxy_disable_session_naming().unwrap_or(false);

        let provider_factory: AcpProviderFactory =
            Arc::new(move |provider_name, model_config, extensions| {
                Box::pin(async move {
                    glxy::providers::create(&provider_name, model_config, extensions).await
                })
            });

        let agent = GlxyAcpAgent::new(
            provider_factory,
            self.config.data_dir.clone(),
            self.config.config_dir.clone(),
            disable_session_naming,
        )
        .await?;
        info!("created ACP agent");

        Ok(Arc::new(agent))
    }
}
