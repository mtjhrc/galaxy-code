use super::print_config_file_saved;
use anyhow::Context;
use cliclack::spinner;
use glxy::config::Config;
use glxy::config::ConfigError;
use glxy::config::signup_tetrate::TetrateAuth;
use glxy::model::ModelConfig;
use glxy::providers::RetryConfig;
use glxy::providers::base::ConfigKey;
use glxy::providers::base::ProviderMetadata;
use glxy::providers::create;
use glxy::providers::provider_test::test_provider_configuration;
use glxy::providers::providers;
use glxy::providers::retry_operation;

async fn handle_oauth_configuration(
    provider: &ProviderMetadata,
    key_name: &str,
) -> anyhow::Result<()> {
    let _ = cliclack::log::info(format!(
        "Configuring {key_name} using OAuth device code flow..."
    ));

    // Create a temporary provider instance to handle OAuth
    let provider_name = &provider.name;
    let temp_model =
        ModelConfig::new(&provider.default_model)?.with_canonical_limits(provider_name);
    match create(provider_name, temp_model, Vec::new()).await {
        Ok(provider) => match provider.configure_oauth().await {
            Ok(_) => {
                let _ = cliclack::log::success("OAuth authentication completed successfully!");
                Ok(())
            }
            Err(e) => {
                let _ = cliclack::log::error(format!("Failed to authenticate: {e}"));
                Err(anyhow::anyhow!(
                    "OAuth authentication failed for {key_name}: {e}"
                ))
            }
        },
        Err(e) => {
            let _ = cliclack::log::error(format!("Failed to create provider for OAuth: {e}"));
            Err(anyhow::anyhow!("Failed to create provider for OAuth: {e}"))
        }
    }
}

fn prompt_unlisted_model(provider_meta: &ProviderMetadata) -> anyhow::Result<String> {
    let model: String = cliclack::input("Enter the model name:")
        .placeholder(&provider_meta.default_model)
        .validate(|input: &String| {
            if input.trim().is_empty() {
                Err("Please enter a model name")
            } else {
                Ok(())
            }
        })
        .interact()?;
    Ok(model.trim().to_string())
}

pub(super) fn store_secret(config: &Config, name: &str, value: &str) -> anyhow::Result<()> {
    match config.set_secret(name, &value) {
        Ok(()) => Ok(()),
        Err(ConfigError::FallbackToFileStorage) => {
            cliclack::log::warning("Keyring unavailable. Credentials saved to the secrets file.")?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

async fn configure_single_key(
    config: &Config,
    provider: &ProviderMetadata,
    key: &ConfigKey,
) -> anyhow::Result<()> {
    let name = key.name.to_ascii_lowercase();
    let existing = if key.secret {
        config.get_secret::<String>(&key.name)
    } else {
        config.get_param::<String>(&name)
    };
    if existing.is_ok()
        && !cliclack::confirm(format!("Change {name}?"))
            .initial_value(false)
            .interact()?
    {
        return Ok(());
    }
    if key.oauth_flow {
        return handle_oauth_configuration(provider, &key.name).await;
    }
    if !key.required
        && existing.is_err()
        && !cliclack::confirm(format!("Configure optional {name}?"))
            .initial_value(false)
            .interact()?
    {
        return Ok(());
    }
    if key.secret {
        let api = name.ends_with("_api_key");
        if api {
            let mut method = cliclack::select(format!("How should Galaxy read {name}?"))
                .item("env", "Environment variable", "Save only its name")
                .item(
                    "store",
                    "Enter an API key",
                    "Use configured credential storage",
                );
            if matches!(provider.name.as_str(), "openrouter" | "tetrate") {
                method = method.item("login", "Sign in through the browser", "");
            }
            let value = match method.interact()? {
                "env" => {
                    let variable = super::api_variable()?;
                    config.set_param(&name, format!("env({variable})"))?;
                    return Ok(());
                }
                "login" if provider.name == "openrouter" => {
                    glxy::config::signup_openrouter::OpenRouterAuth::new()?
                        .complete_flow()
                        .await?
                }
                "login" => TetrateAuth::new()?.complete_flow().await?,
                "store" => cliclack::password(format!("Enter {name}"))
                    .mask('▪')
                    .interact()?,
                _ => unreachable!(),
            };
            store_secret(config, &key.name, &value)?;
            if config.load()?.contains_key(&name) {
                config.delete(&name)?;
            }
        } else {
            let value: String = cliclack::password(format!("Enter {name}"))
                .mask('▪')
                .interact()?;
            store_secret(config, &key.name, &value)?;
        }
    } else {
        let mut input = cliclack::input(format!("Enter {name}"));
        if let Some(default) = &key.default {
            input = input.default_input(default);
        }
        config.set_param(&name, input.interact::<String>()?)?;
    }
    Ok(())
}

pub async fn configure_provider_dialog() -> anyhow::Result<()> {
    // Get global config instance
    let config = Config::global();

    // Get all available providers and their metadata
    let mut available_providers = providers().await;

    // Sort providers alphabetically by display name
    available_providers.sort_by(|a, b| a.0.display_name.cmp(&b.0.display_name));

    // Create selection items from provider metadata
    let provider_items: Vec<(&String, &str, &str)> = available_providers
        .iter()
        .map(|(p, _)| (&p.name, p.display_name.as_str(), p.description.as_str()))
        .collect();

    // Get current default provider if it exists
    let current_provider: Option<String> = config.get_provider().ok();
    let default_provider = current_provider.unwrap_or_default();

    // Select provider
    let provider_name = cliclack::select("Which model provider should we use?")
        .initial_value(&default_provider)
        .items(&provider_items)
        .filter_mode()
        .interact()?;

    // Get the selected provider's metadata
    let (provider_meta, _) = available_providers
        .iter()
        .find(|(p, _)| &p.name == provider_name)
        .context("the selected provider is missing from the provider list")?;

    for key in provider_meta
        .config_keys
        .iter()
        .filter(|k| k.primary || k.oauth_flow)
    {
        configure_single_key(config, provider_meta, key).await?;
    }

    let non_primary_keys: Vec<_> = provider_meta
        .config_keys
        .iter()
        .filter(|k| !k.primary && !k.oauth_flow)
        .collect();
    if !non_primary_keys.is_empty()
        && cliclack::confirm("Would you like to configure advanced settings?")
            .initial_value(false)
            .interact()?
    {
        for key in non_primary_keys {
            configure_single_key(config, provider_meta, key).await?;
        }
    }

    let spin = spinner();
    spin.start("Attempting to fetch supported models...");
    let models_res = {
        let temp_model_config =
            ModelConfig::new(&provider_meta.default_model)?.with_canonical_limits(provider_name);
        let temp_provider = create(provider_name, temp_model_config, Vec::new()).await?;
        retry_operation(&RetryConfig::default(), || async {
            glxy::providers::discovery::list_models(config, temp_provider.as_ref()).await
        })
        .await
    };

    spin.stop("Model lookup finished");
    let models = models_res?;
    let mut choices = cliclack::select("Select a model");
    for model in &models {
        choices = choices.item(Some(model), model, "");
    }
    let model = match choices
        .item(None, "Enter a model ID manually", "")
        .filter_mode()
        .interact()?
    {
        Some(id) => id.clone(),
        None => prompt_unlisted_model(provider_meta)?,
    };
    let spin = spinner();
    spin.start("Testing the selected provider and model");
    let selected = ModelConfig::new(&model)?;
    let result = test_provider_configuration(
        provider_name,
        &model,
        selected.toolshim,
        selected.toolshim_model,
    )
    .await;
    spin.stop("Connection test finished");
    result?;
    config.edit(|values| {
        values.insert("provider".into(), provider_name.clone().into());
        values.insert("model".into(), model.into());
        Ok(())
    })?;
    print_config_file_saved()
}
