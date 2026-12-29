use super::print_config_file_saved;
use glxy::config::Config;
use glxy::config::declarative_providers::CreateCustomProviderParams;
use glxy::config::declarative_providers::create_custom_provider;
use glxy::config::declarative_providers::remove_custom_provider;

/// Prompts the user to collect custom HTTP headers for a provider.
fn collect_custom_headers() -> anyhow::Result<Option<std::collections::HashMap<String, String>>> {
    let use_custom_headers = cliclack::confirm("Does this provider require custom headers?")
        .initial_value(false)
        .interact()?;

    if !use_custom_headers {
        return Ok(None);
    }

    let mut custom_headers = std::collections::HashMap::new();

    loop {
        let header_name: String = cliclack::input("Header name:")
            .placeholder("e.g., x-origin-client-id")
            .required(false)
            .interact()?;

        if header_name.is_empty() {
            break;
        }

        let header_value: String = cliclack::password(format!("Value for '{header_name}':"))
            .mask('▪')
            .interact()?;

        custom_headers.insert(header_name, header_value);

        let add_more = cliclack::confirm("Add another header?")
            .initial_value(false)
            .interact()?;

        if !add_more {
            break;
        }
    }

    if custom_headers.is_empty() {
        Ok(None)
    } else {
        Ok(Some(custom_headers))
    }
}

fn add_provider() -> anyhow::Result<()> {
    let provider_type = cliclack::select("What type of API is this?")
        .item(
            "openai_compatible",
            "OpenAI Compatible",
            "Uses OpenAI API format",
        )
        .item(
            "anthropic_compatible",
            "Anthropic Compatible",
            "Uses Anthropic API format",
        )
        .item(
            "ollama_compatible",
            "Ollama Compatible",
            "Uses Ollama API format",
        )
        .interact()?;

    let display_name: String = cliclack::input("What should we call this provider?")
        .placeholder("Your Provider Name")
        .validate(|input: &String| {
            if input.is_empty() {
                Err("Please enter a name")
            } else {
                Ok(())
            }
        })
        .interact()?;

    let api_url: String = cliclack::input("Provider API URL:")
        .placeholder("https://api.example.com/v1")
        .validate(|input: &String| {
            if !input.starts_with("http://") && !input.starts_with("https://") {
                Err("URL must start with either http:// or https://")
            } else {
                Ok(())
            }
        })
        .interact()?;

    let requires_auth = cliclack::confirm("Does this provider require authentication?")
        .initial_value(true)
        .interact()?;

    let api_key: String = if requires_auth {
        cliclack::password("API key:").mask('▪').interact()?
    } else {
        String::new()
    };

    let models_input: String = cliclack::input("Available models (separate with commas):")
        .placeholder("model-a, model-b, model-c")
        .validate(|input: &String| {
            if input.trim().is_empty() {
                Err("Please enter at least one model name")
            } else {
                Ok(())
            }
        })
        .interact()?;

    let models: Vec<String> = models_input
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let supports_streaming = cliclack::confirm("Does this provider support streaming responses?")
        .initial_value(true)
        .interact()?;

    let base_path_input: String = cliclack::input("API base path (optional, press Enter to skip):")
        .placeholder("e.g., v1/chat/completions or project_id/v1")
        .required(false)
        .interact()?;

    let base_path = if base_path_input.trim().is_empty() {
        None
    } else {
        Some(base_path_input)
    };

    let headers = collect_custom_headers()?;

    create_custom_provider(
        Config::global(),
        CreateCustomProviderParams {
            engine: provider_type.to_string(),
            display_name: display_name.clone(),
            api_url,
            api_key,
            models,
            supports_streaming: Some(supports_streaming),
            headers,
            requires_auth,
            catalog_provider_id: None,
            base_path,
        },
    )?;

    cliclack::outro(format!("Custom provider added: {display_name}"))?;
    Ok(())
}

async fn remove_provider() -> anyhow::Result<()> {
    let custom_providers =
        glxy::config::declarative_providers::load_custom_providers(Config::global())?;

    if custom_providers.is_empty() {
        cliclack::outro("No custom providers added just yet.")?;
        return Ok(());
    }

    let provider_items: Vec<_> = custom_providers
        .iter()
        .map(|p| (p.name.as_str(), p.display_name.as_str(), "Custom provider"))
        .collect();

    let selected_id = cliclack::select("Which custom provider would you like to remove?")
        .items(&provider_items)
        .filter_mode()
        .interact()?;

    // Clean up provider-specific cache files (e.g., OAuth tokens) before removing config
    if let Err(e) = glxy::providers::cleanup_provider(selected_id).await {
        tracing::warn!("Failed to clean up provider cache: {}", e);
    }

    remove_custom_provider(Config::global(), selected_id)?;
    cliclack::outro(format!("Removed custom provider: {selected_id}"))?;
    Ok(())
}

pub async fn configure_custom_provider_dialog() -> anyhow::Result<()> {
    let action = cliclack::select("What would you like to do?")
        .item(
            "add",
            "Add A Custom Provider",
            "Add a new OpenAI/Anthropic/Ollama compatible Provider",
        )
        .item(
            "remove",
            "Remove Custom Provider",
            "Remove an existing custom provider",
        )
        .interact()?;

    match action {
        "add" => add_provider(),
        "remove" => remove_provider().await,
        _ => unreachable!(),
    }?;

    print_config_file_saved()?;

    Ok(())
}
