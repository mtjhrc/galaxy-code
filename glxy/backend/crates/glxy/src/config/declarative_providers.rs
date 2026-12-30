use super::model_settings::ProviderSettings;
use crate::config::Config;
use crate::providers::anthropic::AnthropicProvider;
use crate::providers::base::ModelInfo;
use crate::providers::base::ProviderType;
use crate::providers::ollama::OllamaProvider;
use crate::providers::openai::OpenAiProvider;
use anyhow::Result;
use include_dir::include_dir;
use include_dir::Dir;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;

/// Deserialize an optional string, treating empty/whitespace-only values as None.
fn deserialize_non_empty_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt: Option<String> = Option::deserialize(deserializer)?;
    Ok(opt.filter(|s| !s.trim().is_empty()))
}
use std::collections::HashMap;
use utoipa::ToSchema;

static FIXED_PROVIDERS: Dir = include_dir!("$CARGO_MANIFEST_DIR/src/providers/declarative");

const PROVIDERS: &str = "providers";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProviderEngine {
    OpenAI,
    Ollama,
    Anthropic,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EnvVarConfig {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    /// When true, the field is shown prominently in the UI (not collapsed).
    /// Defaults to the value of `required` if not specified.
    pub primary: Option<bool>,
    pub description: Option<String>,
    pub default: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeclarativeProviderConfig {
    pub name: String,
    pub engine: ProviderEngine,
    pub display_name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub api_key_env: String,
    pub base_url: String,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    pub headers: Option<HashMap<String, String>>,
    pub timeout_seconds: Option<u64>,
    pub supports_streaming: Option<bool>,
    #[serde(default = "default_requires_auth")]
    pub requires_auth: bool,
    #[serde(default)]
    pub catalog_provider_id: Option<String>,
    #[serde(default)]
    pub base_path: Option<String>,
    #[serde(default)]
    pub env_vars: Option<Vec<EnvVarConfig>>,
    #[serde(default)]
    pub dynamic_models: Option<bool>,
    #[serde(default)]
    pub skip_canonical_filtering: bool,
    #[serde(default, deserialize_with = "deserialize_non_empty_string")]
    pub fast_model: Option<String>,
}

fn default_requires_auth() -> bool {
    true
}

impl DeclarativeProviderConfig {
    pub fn id(&self) -> &str {
        &self.name
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    pub fn models(&self) -> &[ModelInfo] {
        &self.models
    }
}

/// Expand `${VAR_NAME}` placeholders in a template string using the given env var configs.
/// Resolves values via Config (secret if `secret`, param otherwise), falls back to `default`.
/// Returns an error if a `required` var is missing.
pub fn expand_env_vars(template: &str, env_vars: &[EnvVarConfig]) -> Result<String> {
    expand_settings(Config::global(), template, env_vars)
}

fn expand_settings(config: &Config, template: &str, env_vars: &[EnvVarConfig]) -> Result<String> {
    let mut result = template.to_string();
    for var in env_vars {
        let placeholder = format!("${{{}}}", var.name);
        if !result.contains(&placeholder) {
            continue;
        }
        let value = if var.secret {
            config.get_secret::<String>(&var.name).ok()
        } else {
            config.get_param::<String>(&var.name).ok()
        };
        let value = match value {
            Some(v) => v,
            None => match &var.default {
                Some(d) => d.clone(),
                None if var.required => {
                    return Err(anyhow::anyhow!(
                        "Required provider setting {} is missing",
                        var.name
                    ));
                }
                None => continue,
            },
        };
        result = result.replace(&placeholder, &value);
    }
    Ok(result)
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoadedProvider {
    pub config: DeclarativeProviderConfig,
    pub is_editable: bool,
}

fn generate_id(display_name: &str, providers: &toml::Table) -> String {
    let normalized = display_name.to_lowercase().replace(' ', "_");
    let base_id = format!("custom_{normalized}");
    let mut candidate = base_id.clone();
    let mut counter = 1;
    while providers.contains_key(&candidate) {
        candidate = format!("{base_id}_{counter}");
        counter += 1;
    }
    candidate
}

fn store_provider(providers: &mut toml::Table, provider: &DeclarativeProviderConfig) -> Result<()> {
    let mut fields = toml::Table::try_from(provider)?;
    fields.remove("name");
    fields.remove("api_key_env");
    // Endpoint edits own the list of IDs, but leave settings on retained IDs intact.
    let previous = providers.get(&provider.name);
    if let Some(tools) = previous.and_then(|p| p.get("tools")) {
        fields.insert("tools".into(), tools.clone());
    }
    let old_models = previous.and_then(|p| p.get("models"));
    let mut models = toml::Table::new();
    for model in &provider.models {
        let id = &model.name;
        anyhow::ensure!(
            !id.trim().is_empty() && !id.contains(char::is_control) && !id.contains('*'),
            "Invalid model ID {id:?}"
        );
        let entry = old_models
            .and_then(|m| m.get(id))
            .cloned()
            .unwrap_or_else(|| toml::Value::Table(toml::Table::new()));
        anyhow::ensure!(
            models.insert(id.clone(), entry).is_none(),
            "Duplicate model ID {id}"
        );
    }
    fields.insert("models".into(), models.into());
    providers.insert(provider.name.clone(), toml::Value::Table(fields));
    Ok(())
}

pub fn generate_api_key_name(id: &str) -> String {
    format!("{}_API_KEY", id.to_uppercase())
}

#[derive(Debug, Clone)]
pub struct CreateCustomProviderParams {
    pub engine: String,
    pub display_name: String,
    pub api_url: String,
    pub api_key: String,
    pub models: Vec<String>,
    pub supports_streaming: Option<bool>,
    pub headers: Option<HashMap<String, String>>,
    pub requires_auth: bool,
    pub catalog_provider_id: Option<String>,
    pub base_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpdateCustomProviderParams {
    pub id: String,
    pub engine: String,
    pub display_name: String,
    pub api_url: String,
    pub api_key: String,
    pub models: Vec<String>,
    pub supports_streaming: Option<bool>,
    pub headers: Option<HashMap<String, String>>,
    pub requires_auth: bool,
    pub catalog_provider_id: Option<String>,
    pub base_path: Option<String>,
}

pub fn create_custom_provider(
    config: &Config,
    params: CreateCustomProviderParams,
) -> Result<DeclarativeProviderConfig> {
    let provider_config = config.update_table(PROVIDERS, |providers| {
        let id = generate_id(&params.display_name, providers);

        let api_key_env = if params.requires_auth {
            generate_api_key_name(&id)
        } else {
            String::new()
        };

        let model_infos: Vec<ModelInfo> = params
            .models
            .into_iter()
            .map(|name| ModelInfo {
                name,
                ..ModelInfo::default()
            })
            .collect();

        let provider_config = DeclarativeProviderConfig {
            name: id.clone(),
            engine: match params.engine.as_str() {
                "openai_compatible" => ProviderEngine::OpenAI,
                "anthropic_compatible" => ProviderEngine::Anthropic,
                "ollama_compatible" => ProviderEngine::Ollama,
                _ => return Err(anyhow::anyhow!("Invalid provider type: {}", params.engine)),
            },
            display_name: params.display_name.clone(),
            description: Some(format!("Custom {} provider", params.display_name)),
            api_key_env,
            base_url: params.api_url,
            models: model_infos,
            headers: params.headers,
            timeout_seconds: None,
            supports_streaming: params.supports_streaming,
            requires_auth: params.requires_auth,
            catalog_provider_id: params.catalog_provider_id,
            base_path: params.base_path,
            env_vars: None,
            dynamic_models: None,
            skip_canonical_filtering: false,
            fast_model: None,
        };

        store_provider(providers, &provider_config)?;
        Ok(provider_config)
    })?;
    if provider_config.requires_auth {
        config.set_secret(&provider_config.api_key_env, &params.api_key)?;
    }
    Ok(provider_config)
}

pub fn update_custom_provider(config: &Config, params: UpdateCustomProviderParams) -> Result<()> {
    let loaded_provider = load_provider(config, &params.id)?;
    let existing_config = loaded_provider.config;
    anyhow::ensure!(
        loaded_provider.is_editable,
        "Cannot edit a bundled provider"
    );

    let api_key_env = if params.requires_auth {
        let api_key_name = if existing_config.api_key_env.is_empty() {
            generate_api_key_name(&params.id)
        } else {
            existing_config.api_key_env.clone()
        };
        if !params.api_key.is_empty() {
            config.set_secret(&api_key_name, &params.api_key)?;
        }
        api_key_name
    } else {
        String::new()
    };

    config.update_table(PROVIDERS, |providers| {
        anyhow::ensure!(
            providers.contains_key(&params.id),
            "Unknown custom provider"
        );
        let model_infos: Vec<ModelInfo> = params
            .models
            .into_iter()
            .map(|name| ModelInfo {
                name,
                ..ModelInfo::default()
            })
            .collect();

        let updated_config = DeclarativeProviderConfig {
            name: params.id.clone(),
            engine: match params.engine.as_str() {
                "openai_compatible" => ProviderEngine::OpenAI,
                "anthropic_compatible" => ProviderEngine::Anthropic,
                "ollama_compatible" => ProviderEngine::Ollama,
                _ => return Err(anyhow::anyhow!("Invalid provider type: {}", params.engine)),
            },
            display_name: params.display_name,
            description: existing_config.description,
            api_key_env,
            base_url: params.api_url,
            models: model_infos,
            headers: match params.headers {
                Some(h) if h.is_empty() => None,
                Some(h) => Some(h),
                None => existing_config.headers,
            },
            timeout_seconds: existing_config.timeout_seconds,
            supports_streaming: params.supports_streaming,
            requires_auth: params.requires_auth,
            catalog_provider_id: params.catalog_provider_id,
            base_path: params.base_path,
            env_vars: existing_config.env_vars,
            dynamic_models: existing_config.dynamic_models,
            skip_canonical_filtering: existing_config.skip_canonical_filtering,
            fast_model: existing_config.fast_model.clone(),
        };

        store_provider(providers, &updated_config)
    })
}

pub fn remove_custom_provider(config: &Config, id: &str) -> Result<()> {
    let removed = config.update_table(PROVIDERS, |providers| {
        anyhow::ensure!(
            providers.get(id).and_then(|p| p.get("engine")).is_some(),
            "Not a custom provider: {id}"
        );
        providers
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!("Unknown custom provider: {id}"))
    })?;
    let key = generate_api_key_name(id);
    if removed.get("requires_auth").and_then(toml::Value::as_bool) == Some(true) {
        config.delete_secret(&key)?;
    }
    Ok(())
}

pub fn load_provider(config: &Config, id: &str) -> Result<LoadedProvider> {
    if let Some(config) = load_custom_providers(config)?
        .into_iter()
        .find(|provider| provider.name == id)
    {
        return Ok(LoadedProvider {
            config,
            is_editable: true,
        });
    }

    for file in FIXED_PROVIDERS.files() {
        if file.path().extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }

        let content = file
            .contents_utf8()
            .ok_or_else(|| anyhow::anyhow!("Failed to read file as UTF-8: {:?}", file.path()))?;

        let config: DeclarativeProviderConfig = match serde_json::from_str(content) {
            Ok(config) => config,
            Err(_) => continue,
        };
        if config.name == id {
            return Ok(LoadedProvider {
                config,
                is_editable: false,
            });
        }
    }

    Err(anyhow::anyhow!("Provider not found: {}", id))
}

pub fn load_custom_providers(config: &Config) -> Result<Vec<DeclarativeProviderConfig>> {
    let Some(value) = config.load()?.remove(PROVIDERS) else {
        return Ok(Vec::new());
    };
    let providers: toml::Table = value.try_into()?;
    let mut custom = Vec::new();
    for (id, value) in providers {
        anyhow::ensure!(!id.trim().is_empty(), "Empty provider ID");
        let mut fields: toml::Table = value.try_into()?;
        // Built-in providers have no endpoint declaration in user settings.
        if !fields.contains_key("engine") {
            anyhow::ensure!(
                fields
                    .keys()
                    .all(|key| matches!(key.as_str(), "dynamic_models" | "tools" | "models")),
                "Provider {id} needs an engine for custom endpoint settings"
            );
            continue;
        }
        let catalog: ProviderSettings = fields.clone().try_into()?;
        fields.remove("models");
        fields
            .entry("display_name")
            .or_insert_with(|| id.clone().into());
        anyhow::ensure!(
            !fields.contains_key("name"),
            "Use the table key as the ID for providers.{id}, omit name"
        );
        anyhow::ensure!(
            !fields.contains_key("api_key_env"),
            "Use a top-level {} = 'env(NAME)' reference for providers.{id}",
            generate_api_key_name(&id).to_ascii_lowercase()
        );
        if fields.get("requires_auth").and_then(toml::Value::as_bool) != Some(false) {
            fields.insert(
                "api_key_env".to_owned(),
                toml::Value::String(generate_api_key_name(&id)),
            );
        }
        fields.insert("name".to_owned(), toml::Value::String(id.clone()));
        let mut provider: DeclarativeProviderConfig = fields
            .try_into()
            .map_err(|error| anyhow::anyhow!("Invalid providers.{id}: {error}"))?;
        provider.models = catalog
            .models
            .into_iter()
            .map(|(name, model)| ModelInfo {
                name,
                context_limit: model.context_limit,
                input_token_cost: model.input_token_cost,
                output_token_cost: model.output_token_cost,
                currency: model.currency,
                supports_cache_control: model.supports_cache_control,
            })
            .collect();
        custom.push(provider);
    }
    Ok(custom)
}

fn load_fixed_providers() -> Result<Vec<DeclarativeProviderConfig>> {
    let mut res = Vec::new();
    for file in FIXED_PROVIDERS.files() {
        if file.path().extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }

        let content = file
            .contents_utf8()
            .ok_or_else(|| anyhow::anyhow!("Failed to read file as UTF-8: {:?}", file.path()))?;

        match serde_json::from_str(content) {
            Ok(config) => res.push(config),
            Err(e) => {
                tracing::warn!(
                    "Skipping invalid declarative provider {:?}: {}",
                    file.path(),
                    e
                );
            }
        }
    }

    Ok(res)
}

pub fn register_declarative_providers(
    config: &Config,
    registry: &mut crate::providers::provider_registry::ProviderRegistry,
) -> Result<()> {
    let fixed_providers = load_fixed_providers()?;
    for config in fixed_providers {
        register_declarative_provider(registry, config, ProviderType::Declarative);
    }

    let custom_providers = load_custom_providers(config)?;
    for provider in &custom_providers {
        anyhow::ensure!(
            !registry.is_builtin(&provider.name),
            "Provider ID {} is reserved",
            provider.name
        );
    }
    registry.remove_custom_providers();
    for config in custom_providers {
        register_declarative_provider(registry, config, ProviderType::Custom);
    }

    Ok(())
}

/// Resolve `${VAR}` placeholders in the config's `base_url` and apply
/// runtime overrides from env_vars. Called lazily (at provider instantiation)
/// so values configured through the UI after startup are picked up.
fn resolve_config(config: &mut DeclarativeProviderConfig) -> Result<()> {
    if let Some(ref env_vars) = config.env_vars {
        config.base_url = expand_env_vars(&config.base_url, env_vars)?;

        // Check for streaming override via env_vars.
        // Config/env may store the value as a string ("true") or a native bool,
        // so try String first, then fall back to bool.
        let global_config = Config::global();
        for var in env_vars {
            if var.name.ends_with("_STREAMING") {
                let val: Option<bool> = global_config
                    .get_param::<String>(&var.name)
                    .ok()
                    .map(|s| s.to_lowercase() == "true")
                    .or_else(|| global_config.get_param::<bool>(&var.name).ok())
                    .or_else(|| var.default.as_deref().map(|d| d.to_lowercase() == "true"));
                if let Some(v) = val {
                    config.supports_streaming = Some(v);
                }
            }
        }
    }
    Ok(())
}

pub fn register_declarative_provider(
    registry: &mut crate::providers::provider_registry::ProviderRegistry,
    config: DeclarativeProviderConfig,
    provider_type: ProviderType,
) {
    // Each closure needs its own owned copy of config because closures are
    // moved into the registry and may be invoked much later than registration.
    // Env var expansion happens lazily inside resolve_base_url so that values
    // configured through the UI after startup are picked up.
    match config.engine {
        ProviderEngine::OpenAI => {
            let captured = config.clone();
            registry.register_with_name::<OpenAiProvider, _>(
                &config,
                provider_type,
                move |model| {
                    let mut cfg = captured.clone();
                    resolve_config(&mut cfg)?;
                    OpenAiProvider::from_custom_config(model, cfg)
                },
            );
        }
        ProviderEngine::Ollama => {
            let captured = config.clone();
            registry.register_with_name::<OllamaProvider, _>(
                &config,
                provider_type,
                move |model| {
                    let mut cfg = captured.clone();
                    resolve_config(&mut cfg)?;
                    OllamaProvider::from_custom_config(model, cfg)
                },
            );
        }
        ProviderEngine::Anthropic => {
            let captured = config.clone();
            registry.register_with_name::<AnthropicProvider, _>(
                &config,
                provider_type,
                move |model| {
                    let mut cfg = captured.clone();
                    resolve_config(&mut cfg)?;
                    AnthropicProvider::from_custom_config(model, cfg)
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_edits_preserve_siblings_and_keep_credentials_separate() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(crate::config::base::BACKEND_CONFIG_FILE);
        let config = Config::new_with_file_secrets(&path, dir.path().join("secrets.toml"))?;
        config.set_param("unrelated", "keep")?;
        let params = CreateCustomProviderParams {
            engine: "openai_compatible".into(),
            display_name: "Test.Provider".into(),
            api_url: "https://example.invalid".into(),
            api_key: "test-secret".into(),
            models: vec!["test-model".into()],
            supports_streaming: Some(true),
            headers: None,
            requires_auth: true,
            catalog_provider_id: None,
            base_path: None,
        };
        let first = create_custom_provider(&config, params.clone())?;
        let second = create_custom_provider(&config, params)?;
        assert_eq!(first.name, "custom_test.provider");
        assert_eq!(second.name, "custom_test.provider_1");
        let text = std::fs::read_to_string(&path)?;
        assert!(!text.contains("test-secret"));
        let doc = text.parse::<toml::Table>()?;
        assert!(doc["providers"][&first.name].get("name").is_none());
        assert_eq!(
            doc["providers"][&first.name]["models"]["test-model"],
            toml::Value::Table(toml::Table::new())
        );
        config.update_table(PROVIDERS, |providers| {
            providers.insert(
                "openai".into(),
                "tools.write = false".parse::<toml::Table>()?.into(),
            );
            let provider = &mut providers[&second.name];
            provider.as_table_mut().unwrap().insert(
                "tools".into(),
                "shell = false".parse::<toml::Table>()?.into(),
            );
            provider["models"]["test-model"] = "temperature = 0.25\ntools.edit = false"
                .parse::<toml::Table>()?
                .into();
            Ok(())
        })?;
        update_custom_provider(
            &config,
            UpdateCustomProviderParams {
                id: second.name.clone(),
                engine: "openai_compatible".into(),
                display_name: "Updated".into(),
                api_url: second.base_url,
                api_key: String::new(),
                models: vec!["test-model".into(), "updated-model".into()],
                supports_streaming: Some(true),
                headers: None,
                requires_auth: true,
                catalog_provider_id: None,
                base_path: None,
            },
        )?;
        remove_custom_provider(&config, &first.name)?;
        let providers = load_custom_providers(&config)?;
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].name, second.name);
        assert_eq!(providers[0].display_name, "Updated");
        let settings = crate::config::model_settings::ModelSettings::load(&config)?;
        assert!(!settings.tool_enabled("openai", "test-model", "write"));
        assert!(!settings.tool_enabled(&second.name, "test-model", "edit"));
        assert!(!settings.tool_enabled(&second.name, "updated-model", "shell"));
        assert_eq!(
            settings.providers[&second.name].models["test-model"].temperature,
            Some(0.25)
        );
        assert_eq!(
            config.get_secret::<String>(&second.api_key_env)?,
            "test-secret"
        );
        assert_eq!(config.get_param::<String>("unrelated")?, "keep");
        Ok(())
    }

    #[test]
    fn test_tanzu_json_deserializes() {
        let json = include_str!("../providers/declarative/tanzu.json");
        let config: DeclarativeProviderConfig =
            serde_json::from_str(json).expect("tanzu.json should parse");
        assert_eq!(config.name, "tanzu_ai");
        assert_eq!(config.display_name, "VMware Tanzu Platform");
        assert!(matches!(config.engine, ProviderEngine::OpenAI));
        assert_eq!(config.api_key_env, "TANZU_AI_API_KEY");
        assert_eq!(
            config.base_url,
            "${TANZU_AI_ENDPOINT}/openai/v1/chat/completions"
        );
        assert_eq!(config.dynamic_models, Some(true));
        assert_eq!(config.supports_streaming, Some(true));

        let env_vars = config.env_vars.as_ref().expect("env_vars should be set");
        assert_eq!(env_vars.len(), 2);
        assert_eq!(env_vars[0].name, "TANZU_AI_ENDPOINT");
        assert!(env_vars[0].required);
        assert!(!env_vars[0].secret);
        assert_eq!(env_vars[1].name, "TANZU_AI_STREAMING");
        assert!(!env_vars[1].required);
        assert_eq!(env_vars[1].default, Some("true".to_string()));

        assert_eq!(config.models.len(), 1);
        assert_eq!(config.models[0].name, "openai/gpt-oss-120b");
    }

    #[test]
    fn test_existing_json_files_still_deserialize_without_new_fields() {
        let json = include_str!("../providers/declarative/groq.json");
        let config: DeclarativeProviderConfig =
            serde_json::from_str(json).expect("groq.json should parse without env_vars");
        assert!(config.env_vars.is_none());
        assert!(config.dynamic_models.is_none());
    }

    #[test]
    fn test_expand_env_vars_replaces_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::new_with_file_secrets(
            dir.path().join("settings.toml"),
            dir.path().join("secrets.toml"),
        )
        .unwrap();
        config
            .set_param("test_expand_host", "https://example.com/api")
            .unwrap();

        let env_vars = vec![EnvVarConfig {
            name: "TEST_EXPAND_HOST".to_string(),
            required: true,
            secret: false,
            primary: None,
            description: None,
            default: None,
        }];

        let result = expand_settings(
            &config,
            "${TEST_EXPAND_HOST}/v1/chat/completions",
            &env_vars,
        )
        .unwrap();
        assert_eq!(result, "https://example.com/api/v1/chat/completions");
    }

    #[test]
    fn test_expand_env_vars_required_missing_errors() {
        let env_vars = vec![EnvVarConfig {
            name: "TEST_EXPAND_MISSING".to_string(),
            required: true,
            secret: false,
            primary: None,
            description: None,
            default: None,
        }];

        let result = expand_env_vars("${TEST_EXPAND_MISSING}/path", &env_vars);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("TEST_EXPAND_MISSING"));
    }

    #[test]
    fn test_expand_env_vars_uses_default_when_missing() {
        let env_vars = vec![EnvVarConfig {
            name: "TEST_EXPAND_DEFAULT".to_string(),
            required: false,
            secret: false,
            primary: None,
            description: None,
            default: Some("https://fallback.example.com".to_string()),
        }];

        let result =
            expand_env_vars("${TEST_EXPAND_DEFAULT}/v1/chat/completions", &env_vars).unwrap();
        assert_eq!(result, "https://fallback.example.com/v1/chat/completions");
    }

    #[test]
    fn test_expand_env_vars_no_placeholders_passthrough() {
        let env_vars = vec![EnvVarConfig {
            name: "UNUSED_VAR".to_string(),
            required: true,
            secret: false,
            primary: None,
            description: None,
            default: None,
        }];

        let result =
            expand_env_vars("https://static.example.com/v1/chat/completions", &env_vars).unwrap();
        assert_eq!(result, "https://static.example.com/v1/chat/completions");
    }

    #[test]
    fn test_expand_env_vars_empty_slice_passthrough() {
        let result = expand_env_vars("${WHATEVER}/path", &[]).unwrap();
        assert_eq!(result, "${WHATEVER}/path");
    }

    #[test]
    fn configured_value_overrides_default() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::new_with_file_secrets(
            dir.path().join("settings.toml"),
            dir.path().join("secrets.toml"),
        )
        .unwrap();
        config
            .set_param("test_expand_override", "https://from-config.com")
            .unwrap();

        let env_vars = vec![EnvVarConfig {
            name: "TEST_EXPAND_OVERRIDE".to_string(),
            required: false,
            secret: false,
            primary: None,
            description: None,
            default: Some("https://from-default.com".to_string()),
        }];

        let result = expand_settings(&config, "${TEST_EXPAND_OVERRIDE}/path", &env_vars).unwrap();
        assert_eq!(result, "https://from-config.com/path");
    }
}
