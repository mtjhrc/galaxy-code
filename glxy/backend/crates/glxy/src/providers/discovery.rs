//! Provider-scoped model discovery and request settings.
use super::base::Provider;
use super::errors::ProviderError;
use crate::config::Config;
use crate::model::ModelConfig;
use anyhow::ensure;
use serde::Deserialize;
use std::collections::HashMap;
use std::collections::HashSet;
use std::future::Future;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Settings {
    providers: HashMap<String, Catalog>,
    predefined_models: Vec<Override>,
    provider: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Catalog {
    dynamic_models: Option<bool>,
    models: Vec<NamedModel>,
}

#[derive(Deserialize)]
struct NamedModel {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    provider: String,
    name: String,
    context_limit: Option<usize>,
    max_tokens: Option<i32>,
    temperature: Option<f32>,
    request_params: Option<HashMap<String, serde_json::Value>>,
}

impl Settings {
    fn load(config: &Config) -> anyhow::Result<Self> {
        let settings: Self = config.load()?.try_into()?;
        let mut seen = HashSet::new();
        for entry in &settings.predefined_models {
            ensure!(
                !entry.provider.trim().is_empty()
                    && !entry.name.trim().is_empty()
                    && !entry.name.contains(char::is_control),
                "Each predefined model needs a provider and model ID"
            );
            ensure!(
                seen.insert((&entry.provider, &entry.name)),
                "Duplicate predefined model {} for {}",
                entry.name,
                entry.provider
            );
            ensure!(
                entry.context_limit != Some(0)
                    && entry.max_tokens.is_none_or(|x| x > 0)
                    && entry.temperature.is_none_or(|x| x.is_finite() && x >= 0.0),
                "Invalid model settings for {} on {}",
                entry.name,
                entry.provider
            );
        }
        Ok(settings)
    }

    fn apply(self, provider: &str, model: &mut ModelConfig) {
        if let Some(entry) = self
            .predefined_models
            .into_iter()
            .find(|item| item.provider == provider && item.name == model.model_name)
        {
            model.context_limit = entry.context_limit.or(model.context_limit);
            model.max_tokens = entry.max_tokens.or(model.max_tokens);
            model.temperature = entry.temperature.or(model.temperature);
            if let Some(params) = entry.request_params {
                model
                    .request_params
                    .get_or_insert_with(HashMap::new)
                    .extend(params);
            }
        }
    }

    async fn list(
        mut self,
        name: &str,
        fetch: impl Future<Output = Result<Vec<String>, ProviderError>>,
    ) -> Result<Vec<String>, ProviderError> {
        let catalog = self.providers.remove(name).unwrap_or_default();
        let mut models: Vec<_> = catalog.models.into_iter().map(|m| m.name).collect();
        models.extend(
            self.predefined_models
                .into_iter()
                .filter(|m| m.provider == name)
                .map(|m| m.name),
        );
        if self.provider.as_deref() == Some(name) {
            models.extend(self.model);
        }
        if catalog.dynamic_models != Some(false) {
            match fetch.await {
                Ok(live) => models.extend(live),
                Err(err) if !models.is_empty() && err.is_endpoint_not_found() => {
                    tracing::warn!(
                        provider = name,
                        "No model list endpoint. Using configured model IDs."
                    );
                }
                Err(err) => return Err(err),
            }
        }
        let mut seen = HashSet::new();
        models.retain(|id| {
            !id.trim().is_empty() && !id.contains(char::is_control) && seen.insert(id.clone())
        });
        Ok(models)
    }
}

/// Query the provider on each picker request. Keep aliases absent from its public list.
pub async fn list_models(
    config: &Config,
    provider: &dyn Provider,
) -> Result<Vec<String>, ProviderError> {
    Settings::load(config)?
        .list(provider.get_name(), provider.fetch_supported_models())
        .await
}

pub(crate) fn apply_overrides(provider: &str, model: &mut ModelConfig) -> anyhow::Result<()> {
    Settings::load(Config::global())?.apply(provider, model);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const SETTINGS: &str = r#"
provider = "a"
model = "Team/shared"
[providers.a]
models = [{name = "alias", context_limit = 2048}]
[providers.b]
dynamic_models = false
[[predefined_models]]
provider = "a"
name = "Team/shared"
temperature = 0.25
context_limit = 4096
request_params = { top_k = 17 }
[[predefined_models]]
provider = "b"
name = "Team/shared"
temperature = 0.75
max_tokens = 123
request_params = { top_k = 42 }
"#;

    #[tokio::test]
    async fn live_models_merge_with_only_this_providers_pins() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("config.toml");
        std::fs::write(&path, SETTINGS)?;
        let config = Config::new(path, "test")?;
        for id in ["first", "second"] {
            let ids = Settings::load(&config)?
                .list("a", async {
                    Ok(vec!["alias".into(), id.into(), id.into()])
                })
                .await?;
            assert_eq!(ids, vec!["alias", "Team/shared", id]);
        }
        let ids = Settings::load(&config)?
            .list("b", async { panic!("disabled discovery polled") })
            .await?;
        assert_eq!(ids, vec!["Team/shared"]);
        assert!(Settings::load(&config)?
            .list("a", async {
                Err(ProviderError::Authentication("bad key".into()))
            })
            .await
            .is_err());
        Ok(())
    }

    #[test]
    fn same_id_different_inference_settings() -> anyhow::Result<()> {
        for (provider, expected) in [
            ("a", (Some(4096), None, Some(0.25), Some(17))),
            ("b", (None, Some(123), Some(0.75), Some(42))),
            ("c", (None, None, None, None)),
        ] {
            let mut model = ModelConfig {
                model_name: "Team/shared".into(),
                ..Default::default()
            };
            toml::from_str::<Settings>(SETTINGS)?.apply(provider, &mut model);
            assert_eq!(
                (
                    model.context_limit,
                    model.max_tokens,
                    model.temperature,
                    model
                        .request_params
                        .as_ref()
                        .and_then(|p| p.get("top_k"))
                        .and_then(serde_json::Value::as_i64)
                ),
                expected
            );
        }
        Ok(())
    }
}
