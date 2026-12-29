//! Explicit API key references. Never expand arbitrary TOML strings.
use super::ConfigError;

pub(super) fn resolve(setting: &str, reference: &toml::Value) -> Result<String, ConfigError> {
    let name = reference
        .as_str()
        .and_then(|s| s.strip_prefix("env("))
        .and_then(|s| s.strip_suffix(')'))
        .filter(|s| {
            !s.is_empty()
                && s.bytes().enumerate().all(|(i, b)| {
                    b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit())
                })
        })
        .ok_or_else(|| {
            ConfigError::DeserializeError(format!("{setting} must be an env(NAME) reference"))
        })?;
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ConfigError::DeserializeError(format!(
                "API key variable {name} for {setting} is missing, empty or invalid UTF-8"
            ))
        })
}
