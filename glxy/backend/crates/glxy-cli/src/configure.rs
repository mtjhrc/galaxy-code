//! Interactive setup for the session server. Live executors belong to the client.
mod custom;
mod local;
mod mcp;
mod provider;
mod settings;

use glxy::config::Config;

const MULTISELECT_VISIBILITY_HINT: &str = "<";

const SETUP_ACTIONS: &[(&str, &str, &str)] = &[
    (
        "local",
        "Find local models",
        "Ollama, Lemonade, oMLX, Gufo or another local server",
    ),
    (
        "provider",
        "Choose a provider and model",
        "Configure credentials and test a connection",
    ),
    (
        "custom",
        "Custom providers",
        "Add or remove an API endpoint",
    ),
    (
        "advanced",
        "Advanced settings",
        "Static MCP servers, permissions and backend settings",
    ),
];

pub async fn handle_configure() -> anyhow::Result<()> {
    let config = Config::global();
    cliclack::intro("Galaxy Code · Session server")?;
    cliclack::log::info(config.path())?;
    let settings = config.load()?;
    if let (Some(provider), Some(model)) = (settings.get("provider"), settings.get("model")) {
        cliclack::log::info(format!("Current selection   {provider} / {model}"))?;
    }
    loop {
        match cliclack::select("What would you like to set up?")
            .items(SETUP_ACTIONS)
            .interact()?
        {
            "local" => {
                if local::discover(config).await? {
                    return print_config_file_saved();
                }
            }
            "provider" => return provider::configure_provider_dialog().await,
            "custom" => return custom::configure_custom_provider_dialog().await,
            "advanced" => match cliclack::select("Session server settings")
                .item(
                    "add",
                    "Add a static MCP server or built-in tool",
                    "Runs on the session server",
                )
                .item("toggle", "Enable or disable servers and tools", "")
                .item("remove", "Remove a server or tool", "")
                .item(
                    "settings",
                    "Permissions and preferences",
                    "Tool permissions, storage and more",
                )
                .item("back", "Back", "")
                .interact()?
            {
                "add" => return mcp::configure_extensions_dialog(),
                "toggle" => return mcp::toggle_extensions_dialog(),
                "remove" => return mcp::remove_extension_dialog(),
                "settings" => return settings::configure_settings_dialog().await,
                "back" => continue,
                _ => unreachable!(),
            },
            _ => unreachable!(),
        }
    }
}

fn print_config_file_saved() -> anyhow::Result<()> {
    cliclack::outro(format!("Saved {}", Config::global().path()))?;
    Ok(())
}

fn api_variable() -> anyhow::Result<String> {
    let name: String = cliclack::input("API key environment variable name")
        .validate(|name: &String| {
            if name.is_empty()
                || !name.bytes().enumerate().all(|(i, b)| {
                    b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit())
                })
            {
                Err("Enter a variable name, never the secret")
            } else if std::env::var(name).is_ok_and(|s| !s.trim().is_empty()) {
                Ok(())
            } else {
                Err("Variable missing or empty")
            }
        })
        .interact()?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn setup_menu() {
        let options = super::SETUP_ACTIONS
            .iter()
            .map(|(_, label, hint)| format!("{label}   {hint}"))
            .collect::<Vec<_>>()
            .join("\n");
        insta::assert_snapshot!(options);
    }
}
