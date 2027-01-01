use crate::agents::ExtensionConfig;
use crate::config::Config;
use crate::config::ConfigError;
use anyhow::anyhow;
use anyhow::bail;
use anyhow::Context;
use anyhow::Result;
use indexmap::IndexMap;
use serde::Deserialize;
use serde::Serialize;
use toml::Table;
use utoipa::ToSchema;

pub const DEFAULT_EXTENSION_TIMEOUT: u64 = 300;
const EXTENSIONS_CONFIG_KEY: &str = "extensions";

#[derive(Debug, Deserialize, Serialize, Clone, ToSchema)]
pub struct ExtensionEntry {
    pub enabled: bool,
    #[serde(flatten)]
    pub config: ExtensionConfig,
}

pub fn name_to_key(name: &str) -> String {
    let mut result = String::with_capacity(name.len());
    for c in name.chars() {
        result.push(match c {
            c if c.is_ascii_alphanumeric() || c == '_' || c == '-' => c,
            c if c.is_whitespace() => continue,
            _ => '_',
        });
    }
    result.to_lowercase()
}

pub(crate) fn is_extension_available(config: &ExtensionConfig) -> bool {
    match config {
        ExtensionConfig::Stdio { .. } | ExtensionConfig::StreamableHttp { .. } => true,
        ExtensionConfig::Internal { .. } => false,
    }
}

fn get_extensions_map_with_config(config: &Config) -> Result<IndexMap<String, ExtensionEntry>> {
    let raw: Table = match config.get_param(EXTENSIONS_CONFIG_KEY) {
        Ok(raw) => raw,
        Err(ConfigError::NotFound(_)) => Table::new(),
        Err(error) => return Err(error.into()),
    };

    let mut extensions_map = IndexMap::with_capacity(raw.len());
    for (key, value) in raw {
        let entry = value
            .try_into::<ExtensionEntry>()
            .with_context(|| format!("Invalid extension config entry '{key}'"))?;
        if !is_extension_available(&entry.config) {
            bail!("Extension '{key}' has a type that cannot be loaded from user configuration");
        }
        extensions_map.insert(key, entry);
    }

    Ok(extensions_map)
}

fn get_extensions_map() -> Result<IndexMap<String, ExtensionEntry>> {
    get_extensions_map_with_config(Config::global())
}

// Edit the stored table directly. Saving the effective configuration here
// would persist unrelated command-line overrides.
fn edit_extensions(change: impl FnOnce(&mut Table) -> Result<()>) -> Result<()> {
    Config::global().update_table(EXTENSIONS_CONFIG_KEY, change)?;
    Ok(())
}

pub fn get_extension_by_name(name: &str) -> Result<Option<ExtensionConfig>> {
    Ok(get_extensions_map()?
        .values()
        .find(|entry| entry.config.name() == name)
        .map(|entry| entry.config.clone()))
}

pub fn set_extension(entry: ExtensionEntry) -> Result<()> {
    edit_extensions(|stored| {
        stored.insert(entry.config.key(), toml::Value::try_from(entry)?);
        Ok(())
    })
}

pub fn remove_extension(key: &str) -> Result<()> {
    edit_extensions(|stored| {
        stored.remove(key);
        Ok(())
    })
}

pub fn set_extension_enabled(key: &str, enabled: bool) -> Result<()> {
    edit_extensions(|stored| {
        let entry = stored
            .get_mut(key)
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| anyhow!("Extension '{key}' not found"))?;
        entry.insert("enabled".into(), toml::Value::Boolean(enabled));
        Ok(())
    })
}

pub fn get_all_extensions() -> Result<Vec<ExtensionEntry>> {
    Ok(get_extensions_map()?.into_values().collect())
}

pub fn get_all_extension_names() -> Result<Vec<String>> {
    Ok(get_extensions_map()?.keys().cloned().collect())
}

pub fn get_enabled_extensions() -> Result<Vec<ExtensionConfig>> {
    Ok(get_all_extensions()?
        .into_iter()
        .filter(|ext| ext.enabled)
        .map(|ext| ext.config)
        .collect())
}

pub fn get_enabled_extensions_with_config(config: &Config) -> Result<Vec<ExtensionConfig>> {
    Ok(get_extensions_map_with_config(config)?
        .into_values()
        .filter(|ext| ext.enabled)
        .map(|ext| ext.config)
        .collect())
}

pub fn resolve_extensions_for_new_session(
    override_extensions: Option<Vec<ExtensionConfig>>,
) -> Result<Vec<ExtensionConfig>> {
    let extensions = match override_extensions {
        Some(extensions) => extensions,
        None => get_enabled_extensions()?,
    };

    let mut available = Vec::with_capacity(extensions.len());
    for extension in extensions {
        if !is_extension_available(&extension) {
            bail!(
                "Extension '{}' has a type that cannot be loaded from user configuration",
                extension.name()
            );
        }
        available.push(extension);
    }
    Ok(available)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn test_config(contents: &str) -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("backend_config.toml");
        let secrets_path = dir.path().join("secrets.toml");
        std::fs::write(&config_path, contents).unwrap();
        let config = Config::new_with_file_secrets(&config_path, &secrets_path).unwrap();
        (dir, config)
    }

    #[test]
    fn missing_extensions_config_is_empty() {
        let (_dir, config) = test_config("");
        assert_eq!(get_enabled_extensions_with_config(&config).unwrap(), vec![]);
    }

    #[test]
    fn malformed_extension_entry_names_the_key() {
        let (_dir, config) =
            test_config("[extensions.broken]\nenabled = true\ntype = 'stdio'\nname = 'broken'\n");

        let error = get_enabled_extensions_with_config(&config).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Invalid extension config entry 'broken'"),
            "{error}"
        );
    }

    #[test]
    fn internal_extension_entry_is_rejected() {
        let (_dir, config) = test_config(
            "[extensions.router]\nenabled = true\ntype = 'internal'\nname = 'router'\ndescription = 'router'\n",
        );

        let error = get_enabled_extensions_with_config(&config).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot be loaded from user configuration"),
            "{error}"
        );
    }
}
