//! Minimal TUI configuration.
//!
//! The TUI is a dumb terminal — all agent/session/provider configuration
//! lives on the session server (goose backend). This module only holds
//! what the TUI process itself needs: paths, display preferences, and
//! the model string to request from the backend.

use std::path::PathBuf;

use galaxy_code_utils_home_dir::find_galaxy_code_home;
use serde::Deserialize;
use serde::Serialize;

// Re-export for TUI code that imports from `galaxy_code_core::config::*`.
pub use galaxy_code_utils_home_dir::find_galaxy_code_home as resolve_galaxy_code_home;

/// Desktop notification settings — re-exported from the config crate.
pub use galaxy_code_config::types::Notifications;

/// How to deliver desktop notifications.
#[derive(Debug, Clone, Default)]
pub enum NotificationMethod {
    #[default]
    Auto,
}

/// Realtime audio configuration.
#[derive(Debug, Clone, Default)]
pub struct RealtimeAudioConfig {
    pub enabled: bool,
    pub speaker: Option<String>,
    pub microphone: Option<String>,
}

/// Stub permissions — the real permissions live on the backend.
#[derive(Debug, Clone)]
pub struct Permissions {
    pub approval_policy: Constrained<galaxy_code_protocol::protocol::AskForApproval>,
    pub sandbox_policy: Constrained<galaxy_code_protocol::protocol::SandboxPolicy>,
}

impl Default for Permissions {
    fn default() -> Self {
        Self {
            approval_policy: Constrained {
                value: galaxy_code_protocol::protocol::AskForApproval::default(),
            },
            sandbox_policy: Constrained {
                value: galaxy_code_protocol::protocol::SandboxPolicy::DangerFullAccess,
            },
        }
    }
}

/// Stub constrained value — wraps a value that may be restricted.
#[derive(Debug, Clone)]
pub struct Constrained<T> {
    value: T,
}

impl<T: Default> Default for Constrained<T> {
    fn default() -> Self {
        Self {
            value: T::default(),
        }
    }
}

impl<T: Clone> Constrained<T> {
    pub fn value(&self) -> T {
        self.value.clone()
    }

    pub fn get(&self) -> &T {
        &self.value
    }

    pub fn set(&mut self, value: T) -> Result<(), String> {
        self.value = value;
        Ok(())
    }

    pub fn can_set(&self, _candidate: &T) -> Result<(), String> {
        Ok(())
    }

    pub fn allow_only(value: T) -> Self {
        Self { value }
    }
}

/// Constraint result alias.
pub type ConstraintResult<T> = Result<T, String>;

/// Stub features — checked by the TUI for UI gating.
#[derive(Debug, Clone, Default)]
pub struct Features;

impl Features {
    pub fn enabled(&self, _feature: galaxy_code_features::Feature) -> bool {
        false
    }

    pub fn set_enabled(
        &mut self,
        _feature: galaxy_code_features::Feature,
        _enabled: bool,
    ) -> Result<(), String> {
        Ok(())
    }

    pub fn get(&self, _feature: &galaxy_code_features::Feature) -> bool {
        false
    }

    pub fn can_set(&self, _candidate: &galaxy_code_features::Feature) -> Result<(), String> {
        Ok(())
    }
}

/// Stub config layer stack — used by the TUI for debug display.
#[derive(Debug, Clone, Default)]
pub struct ConfigLayerStack;

/// Stub model availability NUX config.
#[derive(Debug, Clone, Default)]
pub struct ModelAvailabilityNuxConfig {
    pub hide_world_writable_warning: bool,
    pub hide_rate_limit_model_nudge: bool,
    pub hide_full_access_warning: bool,
    pub hide_gpt5_1_migration_prompt: bool,
    pub hide_gpt_5_1_galaxy_code_max_migration_prompt: bool,
    pub model_migrations: Vec<String>,
}

/// Stub notices config — UI notification preferences.
#[derive(Debug, Clone, Default)]
pub struct Notices {
    pub hide_full_access_warning: Option<bool>,
    pub hide_world_writable_warning: Option<bool>,
    pub hide_rate_limit_model_nudge: Option<bool>,
}

/// Resolved TUI configuration.
#[derive(Debug, Clone)]
pub struct Config {
    // ── Paths ──────────────────────────────────────────────────────
    /// Root data directory (`~/.glxy`).
    pub galaxy_code_home: PathBuf,
    /// Directory containing the TUI settings, separate from runtime data.
    pub config_dir: PathBuf,
    /// Current working directory.
    pub cwd: PathBuf,

    // ── Model ──────────────────────────────────────────────────────
    /// Default model string to request from the backend.
    pub model: Option<String>,
    /// Provider id (e.g. `"lemonade"`). Opaque — passed through to backend.
    pub model_provider_id: String,

    // ── TUI display preferences ────────────────────────────────────
    pub tui_theme: Option<String>,
    pub tui_terminal_title: Option<Vec<String>>,
    pub tui_status_line: Option<Vec<String>>,
    pub tui_alternate_screen: galaxy_code_protocol::config_types::AltScreenMode,
    pub tui_notifications: Notifications,
    pub tui_notification_method: NotificationMethod,
    pub animations: bool,
    pub show_tooltips: bool,
    /// When `true`, checks for GalaxyCode updates on startup and surfaces update prompts.
    /// Set to `false` only if your GalaxyCode updates are centrally managed.
    /// Defaults to `true`.
    pub check_for_update_on_startup: bool,
    pub disable_paste_burst: bool,
    pub realtime_audio: RealtimeAudioConfig,

    // ── Backend-owned fields ─────────────────────────────────────────
    // These exist so the TUI can display/check them. They are
    // populated from ACP SessionConfigured events, not tui_config.toml.
    // TODO: move these to a separate SessionState struct driven by ACP.
    pub permissions: Permissions,
    pub features: Features,
    pub approvals_reviewer: galaxy_code_protocol::config_types::ApprovalsReviewer,
    pub notices: Notices,
    pub config_layer_stack: ConfigLayerStack,
    pub model_availability_nux: ModelAvailabilityNuxConfig,
    pub mcp_servers: std::collections::HashMap<String, galaxy_code_config::types::McpServerConfig>,
    pub active_profile: Option<String>,
    pub feedback_enabled: bool,
    pub startup_warnings: Vec<String>,
    pub windows_sandbox_mode: Option<String>,
    pub model_reasoning_effort: Option<galaxy_code_protocol::openai_models::ReasoningEffort>,
    pub plan_mode_reasoning_effort: Option<galaxy_code_protocol::openai_models::ReasoningEffort>,
    pub model_reasoning_summary: Option<galaxy_code_protocol::config_types::ReasoningSummary>,
    pub model_supports_reasoning_summaries: Option<bool>,
    pub model_context_window: Option<i64>,
    pub service_tier: Option<galaxy_code_protocol::config_types::ServiceTier>,
    pub personality: Option<galaxy_code_protocol::config_types::Personality>,
    pub ephemeral: bool,
    pub show_raw_agent_reasoning: bool,
}

/// What gets deserialized from `tui_config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigToml {
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub tui_theme: Option<String>,
    pub tui_terminal_title: Option<Vec<String>>,
    pub tui_status_line: Option<Vec<String>>,
    pub tui_alternate_screen: Option<galaxy_code_protocol::config_types::AltScreenMode>,
    pub animations: Option<bool>,
    pub show_tooltips: Option<bool>,
    /// When `true`, checks for GalaxyCode updates on startup and surfaces update prompts.
    /// Set to `false` only if your GalaxyCode updates are centrally managed.
    /// Defaults to `true`.
    pub check_for_update_on_startup: Option<bool>,
    pub disable_paste_burst: Option<bool>,
}

impl Config {
    /// Persist the model (and optionally effort) selection to tui_config.toml.
    pub fn persist_model(
        &mut self,
        model: &str,
        effort: Option<galaxy_code_protocol::openai_models::ReasoningEffort>,
    ) -> std::io::Result<()> {
        let config_path = galaxy_code_utils_home_dir::settings::Role::Tui
            .file(&self.config_dir, galaxy_code_config::CONFIG_TOML_FILE);
        let text = if config_path.exists() {
            std::fs::read_to_string(&config_path)?
        } else {
            String::new()
        };
        let mut doc = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;

        // Split "provider/model-name" into provider + model.
        if let Some((provider, model_name)) = model.split_once('/') {
            doc["model_provider"] = toml_edit::value(provider);
            doc["model"] = toml_edit::value(model_name);
        } else {
            doc["model"] = toml_edit::value(model);
        }

        if let Some(effort) = effort {
            doc["model_reasoning_effort"] = toml_edit::value(format!("{effort:?}").to_lowercase());
        }

        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::write(&config_path, doc.to_string())?;

        // Update in-memory state.
        self.model = Some(model.to_string());
        self.model_reasoning_effort = effort;
        Ok(())
    }

    /// Load config from disk.
    pub fn load(cwd: PathBuf) -> std::io::Result<Self> {
        let galaxy_code_home = find_galaxy_code_home()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::NotFound, e))?;
        Self::load_from_dirs(
            cwd,
            galaxy_code_home,
            galaxy_code_utils_home_dir::galaxy_config_dir()?,
        )
    }

    fn load_from_dirs(
        cwd: PathBuf,
        galaxy_code_home: PathBuf,
        config_dir: PathBuf,
    ) -> std::io::Result<Self> {
        let config_path = galaxy_code_utils_home_dir::settings::Role::Tui
            .file(&config_dir, galaxy_code_config::CONFIG_TOML_FILE);
        let mut settings = match std::fs::read_to_string(&config_path) {
            Ok(text) => toml::from_str::<toml::Table>(&text).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to parse {}: {e}", config_path.display()),
                )
            })?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
            Err(err) => return Err(err),
        };
        galaxy_code_utils_home_dir::settings::Role::Tui.apply(&mut settings);
        let toml: ConfigToml = settings.try_into().map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid {}: {e}", config_path.display()),
            )
        })?;

        Ok(Self {
            galaxy_code_home,
            config_dir,
            cwd,
            model: toml.model,
            model_provider_id: toml.model_provider.unwrap_or_default(),
            tui_theme: toml.tui_theme,
            tui_terminal_title: toml.tui_terminal_title,
            tui_status_line: toml.tui_status_line,
            tui_alternate_screen: toml
                .tui_alternate_screen
                .unwrap_or(galaxy_code_protocol::config_types::AltScreenMode::Auto),
            tui_notifications: Notifications::default(),
            tui_notification_method: NotificationMethod::default(),
            animations: toml.animations.unwrap_or(true),
            show_tooltips: toml.show_tooltips.unwrap_or(true),
            check_for_update_on_startup: toml.check_for_update_on_startup.unwrap_or(true),
            disable_paste_burst: toml.disable_paste_burst.unwrap_or(false),
            realtime_audio: RealtimeAudioConfig::default(),
            // Backend-owned fields — defaults, populated from ACP later.
            permissions: Permissions::default(),
            features: Features::default(),
            approvals_reviewer: galaxy_code_protocol::config_types::ApprovalsReviewer::default(),
            notices: Notices::default(),
            config_layer_stack: ConfigLayerStack::default(),
            model_availability_nux: ModelAvailabilityNuxConfig::default(),
            mcp_servers: std::collections::HashMap::new(),
            active_profile: None,
            feedback_enabled: false,
            startup_warnings: Vec::new(),
            windows_sandbox_mode: None,
            model_reasoning_effort: None,
            plan_mode_reasoning_effort: None,
            model_reasoning_summary: None,
            model_supports_reasoning_summaries: None,
            model_context_window: None,
            service_tier: None,
            personality: None,
            ephemeral: false,
            show_raw_agent_reasoning: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Config;
    use pretty_assertions::assert_eq;
    use std::fs;

    #[test]
    fn model_selection_only_updates_tui_config() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let server_file = home.join("backend_config.toml");
        let server_settings = "model = 'server-default'\n";
        fs::write(&server_file, server_settings)?;
        fs::write(home.join("tui_config.toml"), "animations = false\n")?;
        let load = || Config::load_from_dirs(home.to_owned(), home.join("data"), home.to_owned());
        let mut config = load()?;
        assert_eq!(config.model, None);
        config.persist_model("provider/selected", None)?;
        let saved = load()?;
        assert_eq!(saved.model.as_deref(), Some("selected"));
        assert_eq!(saved.model_provider_id, "provider");
        assert!(!saved.animations);
        assert_eq!(fs::read_to_string(server_file)?, server_settings);
        Ok(())
    }
}
