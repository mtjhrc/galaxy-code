pub mod amp_acp;
pub mod anthropic;
pub mod api_client;
pub mod avian;
pub mod azure;
pub mod azureauth;
pub mod base;
#[cfg(feature = "aws-providers")]
pub mod bedrock;
pub mod canonical;
pub mod catalog;
pub mod chatgpt_acp;
pub mod chatgpt_subscription;
pub mod claude_acp;
pub mod claude_code;
pub(crate) mod cli_common;
pub mod copilot_acp;
pub mod cursor_agent;
pub mod databricks;
pub mod discovery;
pub mod embedding;
pub mod errors;
pub mod formats;
mod gcpauth;
pub mod gcpvertexai;
pub mod gemini_cli;
pub mod gemini_oauth;
pub mod githubcopilot;
pub mod google;
mod init;
pub mod litellm;
pub mod nanogpt;
pub mod oauth;
pub mod ollama;
pub mod openai;
pub mod openai_cli;
pub mod openai_compatible;
pub mod openrouter;
pub mod pi_acp;
pub mod provider_registry;
pub mod provider_test;
mod retry;
#[cfg(feature = "aws-providers")]
pub mod sagemaker_tgi;
pub mod snowflake;
pub mod testprovider;
pub mod tetrate;
pub mod toolshim;
pub mod usage_estimator;
pub mod utils;
pub mod venice;
pub mod xai;

pub use init::cleanup_provider;
pub use init::create;
pub use init::create_with_default_model;
pub use init::create_with_named_model;
pub use init::get_from_registry;
pub use init::providers;
pub use init::refresh_custom_providers;
pub use retry::retry_operation;
pub use retry::RetryConfig;

/// Pass Galaxy settings to the AWS SDK without exporting values to other processes.
#[cfg(feature = "aws-providers")]
async fn aws_settings(config: &crate::config::Config) -> anyhow::Result<aws_config::SdkConfig> {
    #[derive(serde::Deserialize)]
    struct Settings {
        aws_profile: Option<String>,
        aws_region: Option<String>,
    }
    let settings: Settings = config.load()?.try_into()?;
    let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());
    if let Some(profile) = settings.aws_profile.filter(|s| !s.is_empty()) {
        loader = loader.profile_name(profile);
    }
    if let Some(region) = settings.aws_region.filter(|s| !s.is_empty()) {
        loader = loader.region(aws_config::Region::new(region));
    }
    Ok(loader.load().await)
}
