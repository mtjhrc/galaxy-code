//! `galaxy-code-core` — minimal TUI configuration and utilities.
//!
//! The agent/session engine lives in the goose backend. This crate only
//! provides the config loader and small helpers the TUI needs.
//!
//! Many modules were deleted during the architecture cleanup. Stub
//! re-exports are provided for backwards compatibility during the
//! transition.

#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod config;
pub mod connectors;

// ── Stub modules for backwards compatibility ───────────────────────
// These re-export enough for existing TUI code to compile.
// TODO: update TUI import paths and remove these.

/// Stub — plugins are managed by the backend.
pub mod plugins {
    #[derive(Debug, Clone, Default)]
    pub struct PluginCapabilitySummary {
        pub name: String,
        pub config_name: String,
        pub display_name: String,
        pub description: Option<String>,
        pub has_skills: bool,
        pub mcp_server_names: Vec<String>,
        pub app_connector_ids: Vec<String>,
    }
    #[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
    pub struct AppConnectorId(pub String);
    #[derive(Debug, Clone, Default)]
    pub struct PluginsManager;
}

/// Stub — utility functions.
pub mod util {
    use galaxy_code_protocol::ThreadId;
    use std::path::Path;

    pub fn normalize_thread_name(name: &str) -> Option<String> {
        Some(name.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn resume_command(name: &str) -> String {
        format!("glxy --resume {name}")
    }

    pub async fn find_thread_name_by_id(
        _home: &Path,
        _id: &ThreadId,
    ) -> Result<Option<String>, std::io::Error> {
        Ok(None)
    }
}

/// Stub — windows sandbox removed.
pub mod windows_sandbox {
    pub const ELEVATED_SANDBOX_NUX_ENABLED: bool = false;

    pub trait WindowsSandboxLevelExt {}
}

// Stub re-exports for TUI code that imported via galaxy_code_core::.
pub async fn find_thread_name_by_id(
    _home: &std::path::Path,
    _id: &galaxy_code_protocol::ThreadId,
) -> Result<Option<String>, std::io::Error> {
    Ok(None)
}

pub async fn find_thread_names_by_ids(
    _home: &std::path::Path,
    _ids: &std::collections::HashSet<galaxy_code_protocol::ThreadId>,
) -> Result<std::collections::HashMap<galaxy_code_protocol::ThreadId, String>, std::io::Error> {
    Ok(std::collections::HashMap::new())
}

pub type ThreadItem = galaxy_code_acp_protocol::Thread;
pub use galaxy_code_acp_protocol::ThreadSortKey;

#[derive(Debug, Clone, Default)]
pub struct ThreadsPage {
    pub items: Vec<ThreadItem>,
    pub next_cursor: Option<String>,
    pub num_scanned_files: usize,
    pub reached_scan_cap: bool,
}

pub async fn read_session_meta_line(
    _path: &std::path::Path,
) -> Result<SessionMetaLine, std::io::Error> {
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "not implemented",
    ))
}

#[derive(Debug, Clone, Default)]
pub struct SessionMetaLine {
    pub meta: SessionMeta,
}

#[derive(Debug, Clone, Default)]
pub struct SessionMeta {
    pub cwd: std::path::PathBuf,
    pub id: galaxy_code_protocol::ThreadId,
}
pub use galaxy_code_protocol::config_types::ModelProviderAuthInfo;

pub mod path_utils {
    pub use galaxy_code_utils_path::*;
}

pub mod mention_syntax {
    pub use galaxy_code_utils_plugins::mention_syntax::*;
}

pub mod message_history {
    pub fn history_metadata(_config: &crate::config::Config) -> (u64, u64) {
        (0, 0)
    }
}

pub mod project_doc {
    use std::path::Path;
    use std::path::PathBuf;
    pub const DEFAULT_PROJECT_DOC_FILENAME: &str = "AGENTS.md";

    pub fn discover_project_doc_paths(cwd: &Path) -> Vec<PathBuf> {
        let p = cwd.join(DEFAULT_PROJECT_DOC_FILENAME);
        if p.exists() { vec![p] } else { Vec::new() }
    }
}

pub mod web_search {
    use galaxy_code_protocol::models::WebSearchAction;

    pub fn web_search_detail(action: Option<&WebSearchAction>, _query: &str) -> String {
        match action {
            Some(WebSearchAction::Search { query, queries }) => {
                query.clone().unwrap_or_else(|| {
                    queries
                        .as_ref()
                        .and_then(|q| q.first())
                        .cloned()
                        .unwrap_or_default()
                })
            }
            Some(WebSearchAction::OpenPage { url }) => url.clone().unwrap_or_default(),
            Some(WebSearchAction::FindInPage { url, pattern }) => format!(
                "{} {}",
                url.as_deref().unwrap_or(""),
                pattern.as_deref().unwrap_or("")
            )
            .trim()
            .to_string(),
            Some(WebSearchAction::Other) | None => String::new(),
        }
    }
}

pub mod otel_init {
    pub fn build_provider(
        _config: &crate::config::Config,
        _version: &str,
        _service_name: Option<&str>,
    ) -> Result<Option<OtelProvider>, String> {
        Ok(None)
    }

    pub struct OtelProvider;
}

pub use galaxy_code_features::FEATURES;
pub use galaxy_code_features::Feature;
pub mod file_watcher {
    pub struct FileWatcherEvent;
}
pub use file_watcher::FileWatcherEvent;

pub mod personality_migration {
    use std::path::Path;
    pub async fn maybe_migrate_personality(_home: &Path) -> Result<(), String> {
        Ok(())
    }
}
