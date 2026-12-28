use crate::agents::extension::PLATFORM_EXTENSIONS;
use crate::agents::ExtensionConfig;
use crate::config::extensions::ExtensionEntry;
use toml::Table;

const EXTENSIONS_CONFIG_KEY: &str = "extensions";

pub fn run_migrations(config: &mut Table) -> bool {
    let mut changed = false;
    changed |= migrate_platform_extensions(config);
    changed
}

fn migrate_platform_extensions(config: &mut Table) -> bool {
    let extensions_key = EXTENSIONS_CONFIG_KEY.to_string();

    let extensions_value = config
        .get(&extensions_key)
        .cloned()
        .unwrap_or(toml::Value::Table(Table::new()));

    let mut extensions_map: Table = match extensions_value {
        toml::Value::Table(m) => m,
        _ => Table::new(),
    };

    let mut needs_save = false;

    for (name, def) in PLATFORM_EXTENSIONS.iter() {
        let ext_key = name.to_string();
        let existing = extensions_map.get(&ext_key);

        let needs_migration = match existing {
            None => true,
            Some(value) => match value.clone().try_into::<ExtensionEntry>() {
                Ok(entry) => match &entry.config {
                    ExtensionConfig::Platform {
                        description,
                        display_name,
                        ..
                    }
                    | ExtensionConfig::Builtin {
                        description,
                        display_name,
                        ..
                    } => {
                        description != def.description
                            || display_name.as_deref() != Some(def.display_name)
                    }
                    _ => true,
                },
                Err(_) => true,
            },
        };

        if needs_migration {
            let existing_entry = existing.and_then(|v| v.clone().try_into::<ExtensionEntry>().ok());

            let enabled = existing_entry
                .as_ref()
                .map(|e| e.enabled)
                .unwrap_or(def.default_enabled);

            // If the extension already exists as type 'builtin', preserve that type
            let is_existing_builtin = existing_entry
                .as_ref()
                .is_some_and(|e| matches!(e.config, ExtensionConfig::Builtin { .. }));

            let config = if is_existing_builtin {
                ExtensionConfig::Builtin {
                    name: def.name.to_string(),
                    description: def.description.to_string(),
                    display_name: Some(def.display_name.to_string()),
                    timeout: None,
                    bundled: Some(true),
                    available_tools: Vec::new(),
                }
            } else {
                ExtensionConfig::Platform {
                    name: def.name.to_string(),
                    description: def.description.to_string(),
                    display_name: Some(def.display_name.to_string()),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                }
            };

            let new_entry = ExtensionEntry { config, enabled };

            if let Ok(value) = toml::Value::try_from(&new_entry) {
                extensions_map.insert(ext_key, value);
                needs_save = true;
            }
        }
    }

    if needs_save {
        config.insert(extensions_key, toml::Value::Table(extensions_map));
    }

    needs_save
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_migrate_platform_extensions_empty_config() {
        let mut config = Table::new();
        let changed = run_migrations(&mut config);

        assert!(changed);
        let extensions_key = EXTENSIONS_CONFIG_KEY.to_string();
        assert!(config.contains_key(&extensions_key));
    }

    #[test]
    fn test_migrate_platform_extensions_preserves_enabled_state() {
        let mut config = Table::new();
        let mut extensions = Table::new();
        let todo_entry = ExtensionEntry {
            config: ExtensionConfig::Platform {
                name: "todo".to_string(),
                description: "old description".to_string(),
                display_name: Some("Old Name".to_string()),
                bundled: Some(true),
                available_tools: Vec::new(),
            },
            enabled: false,
        };
        extensions.insert(
            "todo".to_string(),
            toml::Value::try_from(&todo_entry).unwrap(),
        );
        config.insert(
            EXTENSIONS_CONFIG_KEY.to_string(),
            toml::Value::Table(extensions),
        );

        let changed = run_migrations(&mut config);
        assert!(changed);

        let extensions_key = EXTENSIONS_CONFIG_KEY.to_string();
        let extensions = config.get(&extensions_key).unwrap().as_table().unwrap();
        let todo_key = "todo".to_string();
        let todo_value = extensions.get(&todo_key).unwrap();
        let todo_entry: ExtensionEntry = todo_value.clone().try_into().unwrap();

        assert!(!todo_entry.enabled);
    }

    #[test]
    fn test_migrate_platform_extensions_idempotent() {
        let mut config = Table::new();
        run_migrations(&mut config);

        let changed = run_migrations(&mut config);
        assert!(!changed);
    }
}
