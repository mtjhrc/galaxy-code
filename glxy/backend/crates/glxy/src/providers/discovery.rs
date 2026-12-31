//! Provider-scoped model discovery and request settings.
use super::base::Provider;
use super::errors::ProviderError;
use crate::config::model_settings::ModelSettings;
use crate::config::Config;
use crate::model::ModelConfig;
use std::collections::HashMap;
use std::collections::HashSet;
use std::future::Future;

impl ModelSettings {
    fn apply(mut self, provider: &str, model: &mut ModelConfig) {
        if let Some(entry) = self
            .providers
            .get_mut(provider)
            .and_then(|p| p.models.swap_remove(&model.model_name))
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
        let mut models: Vec<_> = catalog.models.into_keys().collect();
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
    ModelSettings::load(config)?
        .list(provider.get_name(), provider.fetch_supported_models())
        .await
}

pub(crate) fn apply_overrides(provider: &str, model: &mut ModelConfig) -> anyhow::Result<()> {
    ModelSettings::load(Config::global())?.apply(provider, model);
    Ok(())
}

// Discovery and inference use different provider instances. Replace the
// provider's snapshot on each successful listing, including empty listings.
static IMAGE_INPUTS: std::sync::LazyLock<
    std::sync::RwLock<HashMap<String, HashMap<String, bool>>>,
> = std::sync::LazyLock::new(Default::default);

pub(super) fn record_image_inputs(provider: &str, models: &[serde_json::Value]) {
    let inputs = models
        .iter()
        .filter_map(|m| {
            let id = m.get("id")?.as_str()?;
            let modalities = m
                .pointer("/architecture/input_modalities")
                .or_else(|| m.get("input_modalities"))?
                .as_array()?;
            Some((id.to_owned(), modalities.iter().any(|v| v == "image")))
        })
        .collect();
    IMAGE_INPUTS
        .write()
        .unwrap()
        .insert(provider.to_owned(), inputs);
}

pub(crate) fn image_input(provider: &str, model: &str) -> Option<bool> {
    if let Some(value) = IMAGE_INPUTS
        .read()
        .unwrap()
        .get(provider)
        .and_then(|models| models.get(model))
        .copied()
    {
        return Some(value);
    }
    use super::canonical::map_to_canonical_model;
    use super::canonical::CanonicalModelRegistry;
    use super::canonical::Modality;
    let registry = CanonicalModelRegistry::bundled()
        .inspect_err(|err| tracing::warn!(%err,"Cannot read bundled image capabilities"))
        .ok()?;
    let id = map_to_canonical_model(provider, model, registry)?;
    let (provider, model) = id.split_once('/')?;
    let inputs = &registry.get(provider, model)?.modalities.input;
    (!inputs.is_empty()).then(|| inputs.contains(&Modality::Image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const SETTINGS: &str = r#"
provider = "a"
model = "Team/shared"
[providers.a.models.alias]
context_limit = 2048
[providers.a.models."Team/shared"]
temperature = 0.25
context_limit = 4096
request_params = { top_k = 17 }
[providers.b]
dynamic_models = false
[providers.b.models."Team/shared"]
temperature = 0.75
max_tokens = 123
request_params = { top_k = 42 }
[models."Team/*".tools]
edit = false
[models."hidden".tools]
shell = false
"#;

    #[tokio::test]
    async fn live_models_merge_with_only_this_providers_pins() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("config.toml");
        std::fs::write(&path, SETTINGS)?;
        let config = Config::new(path, "test")?;
        for id in ["first", "second"] {
            let ids = ModelSettings::load(&config)?
                .list("a", async {
                    Ok(vec!["alias".into(), id.into(), id.into()])
                })
                .await?;
            assert_eq!(ids, vec!["alias", "Team/shared", id]);
        }
        let ids = ModelSettings::load(&config)?
            .list("b", async { panic!("disabled discovery polled") })
            .await?;
        assert_eq!(ids, vec!["Team/shared"]);
        assert!(ModelSettings::load(&config)?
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
            toml::from_str::<ModelSettings>(SETTINGS)?.apply(provider, &mut model);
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
    #[test]
    fn image_capabilities_follow_each_provider_listing() {
        use serde_json::json;
        record_image_inputs(
            "fixture-a",
            &[json!({"id":"same","architecture":{"input_modalities":["image","text"]}})],
        );
        record_image_inputs(
            "fixture-b",
            &[json!({"id":"same","input_modalities":["text"]})],
        );
        let settings = ModelSettings::default();
        assert!(settings.tool_enabled("fixture-a", "same", "view_image"));
        assert!(!settings.tool_enabled("fixture-b", "same", "view_image"));
        let manual: ModelSettings =
            toml::from_str("[providers.fixture-b.models.same.tools]\nview_image=true").unwrap();
        assert!(manual.tool_enabled("fixture-b", "same", "view_image"));
        assert_eq!(image_input("fixture-a", "same"), Some(true));
        assert_eq!(image_input("fixture-b", "same"), Some(false));
        record_image_inputs("fixture-a", &[]);
        assert_eq!(image_input("fixture-a", "same"), None);
    }
}
