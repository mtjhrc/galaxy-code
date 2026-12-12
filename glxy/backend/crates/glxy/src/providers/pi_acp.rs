use anyhow::Result;
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::acp::extension_configs_to_mcp_servers;
use crate::acp::AcpProvider;
use crate::acp::AcpProviderConfig;
use crate::acp::ACP_CURRENT_MODEL;
use crate::config::search_path::SearchPaths;
use crate::config::Config;
use crate::config::GlxyMode;
use crate::model::ModelConfig;
use crate::providers::base::ProviderDef;
use crate::providers::base::ProviderMetadata;

const PI_ACP_PROVIDER_NAME: &str = "pi-acp";
const PI_ACP_DOC_URL: &str = "https://github.com/anthropics/pi";
const PI_ACP_BINARY: &str = "pi-acp";

pub struct PiAcpProvider;

impl ProviderDef for PiAcpProvider {
    type Provider = AcpProvider;

    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            PI_ACP_PROVIDER_NAME,
            "Pi",
            "Use glxy with Pi via the pi-acp adapter.",
            ACP_CURRENT_MODEL,
            vec![],
            PI_ACP_DOC_URL,
            vec![],
        )
        .with_setup_steps(vec![
            "Install the Pi CLI and the pi-acp adapter",
            "Ensure your Pi CLI is authenticated (run `pi` to verify)",
            "Set in your glxy config file (`~/.config/glxy/config.yaml` on macOS/Linux):\n  GLXY_PROVIDER: pi-acp\n  GLXY_MODEL: current",
            "Restart glxy for changes to take effect",
        ])
    }

    fn from_env(
        model: ModelConfig,
        extensions: Vec<crate::config::ExtensionConfig>,
    ) -> BoxFuture<'static, Result<AcpProvider>> {
        Box::pin(async move {
            let config = Config::global();
            let resolved_command = SearchPaths::builder().with_npm().resolve(PI_ACP_BINARY)?;
            let glxy_mode = config.get_glxy_mode().unwrap_or(GlxyMode::Auto);

            let mode_mapping = HashMap::from([
                (GlxyMode::Auto, "auto".to_string()),
                (GlxyMode::Approve, "approve".to_string()),
                (GlxyMode::SmartApprove, "smart-approve".to_string()),
                (GlxyMode::Chat, "chat".to_string()),
            ]);

            let provider_config = AcpProviderConfig {
                command: resolved_command,
                args: vec![],
                env: vec![],
                env_remove: vec![],
                work_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                mcp_servers: extension_configs_to_mcp_servers(&extensions),
                session_mode_id: Some(mode_mapping[&glxy_mode].clone()),
                mode_mapping,
                notification_callback: None,
            };

            let metadata = Self::metadata();
            AcpProvider::connect(metadata.name, model, glxy_mode, provider_config).await
        })
    }
}
