use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use thiserror::Error;
use utoipa::ToSchema;

pub const DEFAULT_CONTEXT_LIMIT: usize = 128_000;

#[derive(Debug, Clone, Deserialize)]
struct PredefinedModel {
    name: String,
    #[serde(default)]
    context_limit: Option<usize>,
    #[serde(default)]
    request_params: Option<HashMap<String, Value>>,
}

#[derive(Error, Debug)]
pub enum ConfigError {
    #[error("Invalid model settings: {0}")]
    Settings(#[from] crate::config::ConfigError),
    #[error("Value for '{0}' is out of valid range: {1}")]
    InvalidRange(String, String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ModelConfig {
    pub model_name: String,
    pub context_limit: Option<usize>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<i32>,
    pub toolshim: bool,
    pub toolshim_model: Option<String>,
    #[serde(skip)]
    pub fast_model_config: Option<Box<ModelConfig>>,
    /// Provider-specific request parameters (e.g., anthropic_beta headers)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_params: Option<HashMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
}

impl ModelConfig {
    pub fn new(model_name: &str) -> Result<Self, ConfigError> {
        Self::from_settings(model_name, crate::config::Config::global())
    }

    fn from_settings(
        model_name: &str,
        config: &crate::config::Config,
    ) -> Result<Self, ConfigError> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Settings {
            context_limit: Option<usize>,
            max_tokens: Option<i32>,
            temperature: Option<f32>,
            toolshim: bool,
            toolshim_ollama_model: Option<String>,
            predefined_models: Vec<PredefinedModel>,
        }
        let settings: Settings = config
            .load()?
            .try_into()
            .map_err(crate::config::ConfigError::from)?;
        let predefined = settings
            .predefined_models
            .into_iter()
            .find(|m| m.name == model_name);
        let context_limit = settings
            .context_limit
            .or_else(|| predefined.as_ref().and_then(|m| m.context_limit));
        if context_limit == Some(0) {
            return Err(ConfigError::InvalidRange(
                "context_limit".into(),
                "must be greater than 0".into(),
            ));
        }
        if settings.max_tokens.is_some_and(|tokens| tokens <= 0) {
            return Err(ConfigError::InvalidRange(
                "max_tokens".into(),
                "must be greater than 0".into(),
            ));
        }
        if settings
            .temperature
            .is_some_and(|temp| !temp.is_finite() || temp < 0.0)
        {
            return Err(ConfigError::InvalidRange(
                "temperature".into(),
                "must be finite and nonnegative".into(),
            ));
        }
        if settings
            .toolshim_ollama_model
            .as_ref()
            .is_some_and(|m| m.trim().is_empty())
        {
            return Err(ConfigError::InvalidRange(
                "toolshim_ollama_model".into(),
                "cannot be empty".into(),
            ));
        }
        Ok(Self {
            model_name: model_name.to_owned(),
            context_limit,
            temperature: settings.temperature,
            max_tokens: settings.max_tokens,
            toolshim: settings.toolshim,
            toolshim_model: settings.toolshim_ollama_model,
            request_params: predefined.and_then(|m| m.request_params),
            ..Default::default()
        })
    }

    pub fn with_canonical_limits(mut self, provider_name: &str) -> Self {
        if let Some(canonical) =
            crate::providers::canonical::maybe_get_canonical_model(provider_name, &self.model_name)
        {
            if self.context_limit.is_none() {
                self.context_limit = Some(canonical.limit.context);
            }
            if self.max_tokens.is_none() {
                self.max_tokens = canonical.limit.output.map(|o| o as i32);
            }
            if self.reasoning.is_none() {
                self.reasoning = canonical.reasoning;
            }
        }

        self
    }

    pub fn with_context_limit(mut self, limit: Option<usize>) -> Self {
        if limit.is_some() {
            self.context_limit = limit;
        }
        self
    }

    pub fn with_temperature(mut self, temp: Option<f32>) -> Self {
        self.temperature = temp;
        self
    }

    pub fn with_max_tokens(mut self, tokens: Option<i32>) -> Self {
        self.max_tokens = tokens;
        self
    }

    pub fn with_toolshim(mut self, toolshim: bool) -> Self {
        self.toolshim = toolshim;
        self
    }

    pub fn with_toolshim_model(mut self, model: Option<String>) -> Self {
        self.toolshim_model = model;
        self
    }

    pub fn with_fast(
        mut self,
        fast_model_name: &str,
        provider_name: &str,
    ) -> Result<Self, ConfigError> {
        // Create a full ModelConfig for the fast model with proper canonical lookup
        let fast_config = ModelConfig::new(fast_model_name)?.with_canonical_limits(provider_name);
        self.fast_model_config = Some(Box::new(fast_config));
        Ok(self)
    }

    pub fn with_request_params(mut self, params: Option<HashMap<String, Value>>) -> Self {
        self.request_params = params;
        self
    }

    pub fn use_fast_model(&self) -> Self {
        if let Some(fast_config) = &self.fast_model_config {
            *fast_config.clone()
        } else {
            self.clone()
        }
    }

    pub fn context_limit(&self) -> usize {
        self.context_limit.unwrap_or(DEFAULT_CONTEXT_LIMIT)
    }

    pub fn is_openai_reasoning_model(&self) -> bool {
        const DATABRICKS_MODEL_NAME_PREFIXES: &[&str] = &["goose-", "databricks-"];
        const REASONING_PREFIXES: &[&str] = &["o1", "o3", "o4", "gpt-5"];

        let base = DATABRICKS_MODEL_NAME_PREFIXES
            .iter()
            .find_map(|p| self.model_name.strip_prefix(p))
            .unwrap_or(&self.model_name);

        REASONING_PREFIXES.iter().any(|p| base.starts_with(p))
    }

    pub fn max_output_tokens(&self) -> i32 {
        if let Some(tokens) = self.max_tokens {
            return tokens;
        }

        4_096
    }

    pub fn get_config_param<T: for<'de> serde::Deserialize<'de>>(
        &self,
        request_key: &str,
        config_key: &str,
    ) -> Option<T> {
        self.request_params
            .as_ref()
            .and_then(|params| params.get(request_key))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .or_else(|| {
                crate::config::Config::global()
                    .get_param::<T>(config_key)
                    .ok()
            })
    }

    pub fn new_or_fail(model_name: &str) -> ModelConfig {
        ModelConfig::new(model_name)
            .unwrap_or_else(|_| panic!("Failed to create model config for {}", model_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_settings_use_toml_and_validate_limits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("backend_config.toml");
        let config =
            crate::config::Config::new_with_file_secrets(&path, dir.path().join("secrets.toml"))
                .unwrap();
        for bad in [
            "max_tokens = -1",
            "max_tokens = 0",
            "max_tokens = 'bad'",
            "context_limit = 0",
            "temperature = -1.0",
            "toolshim_ollama_model = ''",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(ModelConfig::from_settings("test", &config).is_err());
        }
        std::fs::write(&path, "max_tokens = 8192\ntemperature = 0.5\ntoolshim = true\n[[predefined_models]]\nname = 'test'\ncontext_limit = 4096").unwrap();
        let model = ModelConfig::from_settings("test", &config).unwrap();
        assert_eq!(
            (
                model.max_tokens,
                model.temperature,
                model.toolshim,
                model.context_limit
            ),
            (Some(8192), Some(0.5), true, Some(4096))
        );
    }

    #[test]
    fn test_get_config_param() {
        let mut params = HashMap::new();
        params.insert("effort".to_string(), serde_json::json!("low"));

        let config_with_params = ModelConfig {
            model_name: "test".to_string(),
            request_params: Some(params),
            ..Default::default()
        };

        let config_without_params = ModelConfig {
            request_params: None,
            ..config_with_params.clone()
        };

        assert_eq!(
            config_with_params.get_config_param::<String>("effort", "CLAUDE_THINKING_EFFORT"),
            Some("low".to_string())
        );
        assert_eq!(
            config_without_params.get_config_param::<String>("effort", "CLAUDE_THINKING_EFFORT"),
            None
        );
        assert_eq!(
            config_without_params
                .get_config_param::<String>("nonexistent", "NONEXISTENT_CONFIG_KEY"),
            None
        );
    }

    mod with_canonical_limits {
        use super::*;

        #[test]
        fn sets_limits_from_canonical_model() {
            let config = ModelConfig::new_or_fail("gpt-4o").with_canonical_limits("openai");

            assert_eq!(config.context_limit, Some(128_000));
            assert_eq!(config.max_tokens, Some(16_384));
            assert_eq!(config.reasoning, Some(false));
        }

        #[test]
        fn does_not_override_existing_context_limit() {
            let mut config = ModelConfig::new_or_fail("gpt-4o");
            config.context_limit = Some(64_000);
            let config = config.with_canonical_limits("openai");

            assert_eq!(config.context_limit, Some(64_000));
        }

        #[test]
        fn does_not_override_existing_max_tokens() {
            let mut config = ModelConfig::new_or_fail("gpt-4o");
            config.max_tokens = Some(1_000);
            let config = config.with_canonical_limits("openai");

            assert_eq!(config.max_tokens, Some(1_000));
        }

        #[test]
        fn unknown_model_leaves_fields_none() {
            let config =
                ModelConfig::new_or_fail("totally-unknown-model").with_canonical_limits("openai");

            assert_eq!(config.context_limit, None);
            assert_eq!(config.max_tokens, None);
            assert_eq!(config.reasoning, None);
        }
    }

    mod is_openai_reasoning_model {
        use super::*;

        #[test]
        fn bare_reasoning_models() {
            assert!(ModelConfig::new_or_fail("o1").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("o1-preview").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("o3").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("o3-mini").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("o4-mini").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("gpt-5").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("gpt-5-3-codex").is_openai_reasoning_model());
        }

        #[test]
        fn goose_prefixed_reasoning_models() {
            assert!(ModelConfig::new_or_fail("goose-o3-mini").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("goose-o4-mini").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("goose-gpt-5").is_openai_reasoning_model());
        }

        #[test]
        fn databricks_prefixed_reasoning_models() {
            assert!(ModelConfig::new_or_fail("databricks-o3-mini").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("databricks-o4-mini").is_openai_reasoning_model());
            assert!(ModelConfig::new_or_fail("databricks-gpt-5").is_openai_reasoning_model());
        }

        #[test]
        fn non_reasoning_models() {
            assert!(!ModelConfig::new_or_fail("claude-sonnet-4").is_openai_reasoning_model());
            assert!(!ModelConfig::new_or_fail("gpt-4o").is_openai_reasoning_model());
            assert!(
                !ModelConfig::new_or_fail("databricks-claude-sonnet-4").is_openai_reasoning_model()
            );
            assert!(!ModelConfig::new_or_fail("goose-claude-sonnet-4").is_openai_reasoning_model());
            assert!(!ModelConfig::new_or_fail("llama-3-70b").is_openai_reasoning_model());
        }
    }
}
