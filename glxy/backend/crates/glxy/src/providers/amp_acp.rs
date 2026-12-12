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

const AMP_ACP_PROVIDER_NAME: &str = "amp-acp";
const AMP_ACP_DOC_URL: &str = "https://ampcode.com";
const AMP_ACP_BINARY: &str = "amp-acp";

pub struct AmpAcpProvider;

impl ProviderDef for AmpAcpProvider {
    type Provider = AcpProvider;

    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            AMP_ACP_PROVIDER_NAME,
            "Amp",
            "Use glxy with your Amp subscription via the amp-acp adapter.",
            ACP_CURRENT_MODEL,
            vec![],
            AMP_ACP_DOC_URL,
            vec![],
        )
        .with_setup_steps(vec![
            "Install the Amp CLI: `curl -fsSL https://ampcode.com/install.sh | bash`",
            "Install the ACP adapter: `npm install -g amp-acp`",
            "Ensure your Amp CLI is authenticated (run `amp` to verify)",
            "Set in your glxy config file (`~/.config/glxy/config.yaml` on macOS/Linux):\n  GLXY_PROVIDER: amp-acp\n  GLXY_MODEL: current",
            "Restart glxy for changes to take effect",
        ])
    }

    fn from_env(
        model: ModelConfig,
        extensions: Vec<crate::config::ExtensionConfig>,
    ) -> BoxFuture<'static, Result<AcpProvider>> {
        Box::pin(async move {
            let config = Config::global();
            let resolved_command = SearchPaths::builder().with_npm().resolve(AMP_ACP_BINARY)?;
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
