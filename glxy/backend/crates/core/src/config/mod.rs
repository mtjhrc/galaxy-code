//! Minimal TUI configuration.
//!
//! The TUI is a dumb terminal — all agent/session/provider configuration
//! lives on the session server (goose backend). This module only holds
//! what the TUI process itself needs: paths, display preferences, and
//! the model string to request from the backend.

use std::path::PathBuf;

use galaxy_code_utils_home_dir::find_galaxy_code_home;
use serde::{Deserialize, Serialize};

pub use galaxy_code_utils_home_dir::find_galaxy_code_home as resolve_galaxy_code_home;

/// Resolved TUI configuration.
#[derive(Debug, Clone)]
pub struct Config {
    // ── Paths ──────────────────────────────────────────────────────
    /// Root data directory (`$GLXY_HOME` or `~/.glxy`).
    pub galaxy_code_home: PathBuf,
    /// Current working directory.
    pub cwd: PathBuf,

    // ── Model ──────────────────────────────────────────────────────
    /// Default model string to request from the backend (e.g. `"lemonade/Qwen3-4B"`).
    pub model: Option<String>,
    /// Provider id (e.g. `"lemonade"`). Opaque — passed through to backend.
    pub model_provider_id: String,

    // ── TUI display preferences ────────────────────────────────────
    pub tui_theme: Option<String>,
    pub animations: bool,
    pub show_tooltips: bool,
}

/// What gets deserialized from `config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConfigToml {
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub tui_theme: Option<String>,
    pub animations: Option<bool>,
    pub show_tooltips: Option<bool>,
}

impl Config {
    /// Load config from disk.
    pub fn load(cwd: PathBuf) -> std::io::Result<Self> {
        let galaxy_code_home = find_galaxy_code_home()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::NotFound, e))?;
        let config_path = galaxy_code_home.join("config.toml");
        let toml: ConfigToml = if config_path.exists() {
            let text = std::fs::read_to_string(&config_path)?;
            toml::from_str(&text).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to parse {}: {e}", config_path.display()),
                )
            })?
        } else {
            ConfigToml::default()
        };

        Ok(Self {
            galaxy_code_home,
            cwd,
            model: toml.model,
            model_provider_id: toml.model_provider.unwrap_or_default(),
            tui_theme: toml.tui_theme,
            animations: toml.animations.unwrap_or(true),
            show_tooltips: toml.show_tooltips.unwrap_or(true),
        })
    }
}
