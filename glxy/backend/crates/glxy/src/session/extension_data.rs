// Extension data management for sessions
// Provides a simple way to store extension-specific data with versioned keys

use crate::config::base::Config;
use crate::config::extensions::is_extension_available;
use crate::config::ExtensionConfig;
use crate::session::SessionManager;
use anyhow::Result;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use utoipa::ToSchema;

/// Extension data containing all extension states
/// Keys are in format "extension_name.version" (e.g., "alpha.v0")
#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct ExtensionData {
    #[serde(flatten)]
    pub extension_states: HashMap<String, Value>,
}

impl ExtensionData {
    /// Create a new empty ExtensionData
    pub fn new() -> Self {
        Self {
            extension_states: HashMap::new(),
        }
    }

    /// Get extension state for a specific extension and version
    pub fn get_extension_state(&self, extension_name: &str, version: &str) -> Option<&Value> {
        let key = format!("{}.{}", extension_name, version);
        self.extension_states.get(&key)
    }

    /// Set extension state for a specific extension and version
    pub fn set_extension_state(&mut self, extension_name: &str, version: &str, state: Value) {
        let key = format!("{}.{}", extension_name, version);
        self.extension_states.insert(key, state);
    }
}

/// Helper trait for extension-specific state management
pub trait ExtensionState: Sized + Serialize + for<'de> Deserialize<'de> {
    /// The name of the extension
    const EXTENSION_NAME: &'static str;

    /// The version of the extension state format
    const VERSION: &'static str;

    /// Convert from JSON value
    fn from_value(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).map_err(|e| {
            anyhow::anyhow!(
                "Failed to deserialize {} state: {}",
                Self::EXTENSION_NAME,
                e
            )
        })
    }

    /// Convert to JSON value
    fn to_value(&self) -> Result<Value> {
        serde_json::to_value(self).map_err(|e| {
            anyhow::anyhow!("Failed to serialize {} state: {}", Self::EXTENSION_NAME, e)
        })
    }

    /// Get state from extension data
    fn from_extension_data(extension_data: &ExtensionData) -> Result<Option<Self>> {
        extension_data
            .get_extension_state(Self::EXTENSION_NAME, Self::VERSION)
            .map(Self::from_value)
            .transpose()
    }

    /// Save state to extension data
    fn to_extension_data(&self, extension_data: &mut ExtensionData) -> Result<()> {
        let value = self.to_value()?;
        extension_data.set_extension_state(Self::EXTENSION_NAME, Self::VERSION, value);
        Ok(())
    }
}

/// Enabled extensions state implementation for storing which extensions are active
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnabledExtensionsState {
    pub extensions: Vec<ExtensionConfig>,
}

impl ExtensionState for EnabledExtensionsState {
    const EXTENSION_NAME: &'static str = "enabled_extensions";
    const VERSION: &'static str = "v0";
}

impl EnabledExtensionsState {
    pub fn new(extensions: Vec<ExtensionConfig>) -> Self {
        Self { extensions }
    }

    pub fn from_extension_data(extension_data: &ExtensionData) -> Result<Option<Self>> {
        let Some(state) = <Self as ExtensionState>::from_extension_data(extension_data)? else {
            return Ok(None);
        };
        if let Some(extension) = state
            .extensions
            .iter()
            .find(|extension| !is_extension_available(extension))
        {
            anyhow::bail!(
                "Stored extension '{}' has a type that cannot be loaded from user configuration",
                extension.name()
            );
        }
        Ok(Some(state))
    }

    pub fn extensions_or_default(
        extension_data: Option<&ExtensionData>,
        config: &Config,
    ) -> Result<Vec<ExtensionConfig>> {
        if let Some(extension_data) = extension_data {
            if let Some(state) = Self::from_extension_data(extension_data)? {
                return Ok(state.extensions);
            }
        }
        crate::config::extensions::get_enabled_extensions_with_config(config)
    }

    pub async fn for_session(
        session_manager: &SessionManager,
        session_id: &str,
        config: &Config,
    ) -> Result<Vec<ExtensionConfig>> {
        let session = session_manager.get_session(session_id, false).await?;
        Self::extensions_or_default(Some(&session.extension_data), config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_EXTENSION_TIMEOUT;
    use pretty_assertions::assert_eq;
    use serde_json::json;
    use tempfile::NamedTempFile;
    use test_case::test_case;

    fn test_config() -> Config {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        Config::new_with_file_secrets(config_file.path(), secrets_file.path()).unwrap()
    }

    fn test_extension() -> ExtensionConfig {
        ExtensionConfig::stdio("external", "external-cmd", "dev", DEFAULT_EXTENSION_TIMEOUT)
    }

    fn extension_data_with(extensions: Vec<ExtensionConfig>) -> ExtensionData {
        let mut data = ExtensionData::new();
        EnabledExtensionsState::new(extensions)
            .to_extension_data(&mut data)
            .unwrap();
        data
    }

    #[test_case(
        Some(extension_data_with(vec![test_extension()])),
        Some(vec![test_extension()])
        ; "prefers_session_data"
    )]
    #[test_case(None, None ; "no_session_falls_back_to_config")]
    #[test_case(Some(ExtensionData::default()), None ; "empty_session_data_falls_back_to_config")]
    fn test_extensions_or_default(
        extension_data: Option<ExtensionData>,
        expected: Option<Vec<ExtensionConfig>>,
    ) {
        let config = test_config();
        let expected = expected.unwrap_or_else(|| {
            crate::config::extensions::get_enabled_extensions_with_config(&config).unwrap()
        });
        assert_eq!(
            EnabledExtensionsState::extensions_or_default(extension_data.as_ref(), &config)
                .unwrap(),
            expected,
        );
    }

    #[test]
    fn malformed_extension_state_is_an_error() {
        let config = test_config();
        let mut data = ExtensionData::new();
        data.set_extension_state(
            "enabled_extensions",
            "v0",
            json!({"extensions": "not-an-array"}),
        );

        let error =
            EnabledExtensionsState::extensions_or_default(Some(&data), &config).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Failed to deserialize enabled_extensions state"),
            "{error}"
        );
    }

    #[test]
    fn test_extension_data_basic_operations() {
        let mut extension_data = ExtensionData::new();

        // Test setting and getting extension state
        let state = json!({"content": "- Task 1\n- Task 2"});
        extension_data.set_extension_state("alpha", "v0", state.clone());

        assert_eq!(
            extension_data.get_extension_state("alpha", "v0"),
            Some(&state)
        );
        assert_eq!(extension_data.get_extension_state("alpha", "v1"), None);
    }

    #[test]
    fn test_multiple_extension_states() {
        let mut extension_data = ExtensionData::new();

        // Add multiple extension states
        extension_data.set_extension_state("alpha", "v0", json!("alpha content"));
        extension_data.set_extension_state("beta", "v1", json!({"items": ["item1", "item2"]}));
        extension_data.set_extension_state("gamma", "v2", json!({"setting": true}));

        // Check all states exist
        assert_eq!(extension_data.extension_states.len(), 3);
        assert!(extension_data.get_extension_state("alpha", "v0").is_some());
        assert!(extension_data.get_extension_state("beta", "v1").is_some());
        assert!(extension_data.get_extension_state("gamma", "v2").is_some());
    }

    #[test]
    fn test_extension_data_serialization() {
        let mut extension_data = ExtensionData::new();
        extension_data.set_extension_state("alpha", "v0", json!("alpha content"));
        extension_data.set_extension_state("beta", "v1", json!({"key": "value"}));

        // Serialize to JSON
        let json = serde_json::to_value(&extension_data).unwrap();

        // Check the structure
        assert!(json.is_object());
        assert_eq!(json.get("alpha.v0"), Some(&json!("alpha content")));
        assert_eq!(json.get("beta.v1"), Some(&json!({"key": "value"})));

        // Deserialize back
        let deserialized: ExtensionData = serde_json::from_value(json).unwrap();
        assert_eq!(
            deserialized.get_extension_state("alpha", "v0"),
            Some(&json!("alpha content"))
        );
        assert_eq!(
            deserialized.get_extension_state("beta", "v1"),
            Some(&json!({"key": "value"}))
        );
    }
}
