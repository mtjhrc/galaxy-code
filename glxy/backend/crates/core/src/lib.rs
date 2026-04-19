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
    pub struct PluginCapabilitySummary { pub name: String }
    #[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
    pub struct AppConnectorId(pub String);
    #[derive(Debug, Clone, Default)]
    pub struct PluginsManager;
}

/// Stub — utility functions.
pub mod util {
    use std::path::Path;
    use galaxy_code_protocol::ThreadId;

    pub fn normalize_thread_name(name: &str) -> String {
        name.trim().to_string()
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
) -> Result<Option<String>, std::io::Error> { Ok(None) }

pub async fn find_thread_names_by_ids(
    _home: &std::path::Path,
    _ids: &[galaxy_code_protocol::ThreadId],
) -> std::collections::HashMap<galaxy_code_protocol::ThreadId, String> {
    std::collections::HashMap::new()
}

pub use galaxy_code_acp_protocol::Cursor;
pub type ThreadItem = galaxy_code_acp_protocol::Thread;
pub use galaxy_code_acp_protocol::ThreadSortKey;

#[derive(Debug, Clone, Default)]
pub struct ThreadsPage {
    pub items: Vec<ThreadItem>,
    pub next_cursor: Option<String>,
}

pub fn read_session_meta_line(_path: &std::path::Path) -> Result<SessionMetaLine, std::io::Error> {
    Err(std::io::Error::new(std::io::ErrorKind::NotFound, "not implemented"))
}

#[derive(Debug, Clone, Default)]
pub struct SessionMetaLine {
    pub meta: SessionMeta,
}

#[derive(Debug, Clone, Default)]
pub struct SessionMeta {
    pub cwd: std::path::PathBuf,
}
pub use galaxy_code_protocol::config_types::ModelProviderAuthInfo;

pub mod path_utils {
    pub use galaxy_code_utils_path::*;
}

pub mod mention_syntax {
    pub use galaxy_code_utils_plugins::mention_syntax::*;
}

pub mod message_history {
    pub fn history_metadata(
        _config: &crate::config::Config,
    ) -> (u64, u64) {
        (0, 0)
    }
}

pub mod project_doc {
    use std::path::{Path, PathBuf};
    pub const DEFAULT_PROJECT_DOC_FILENAME: &str = "AGENTS.md";

    pub fn discover_project_doc_paths(cwd: &Path) -> Vec<PathBuf> {
        let p = cwd.join(DEFAULT_PROJECT_DOC_FILENAME);
        if p.exists() { vec![p] } else { Vec::new() }
    }
}

pub mod web_search {
    pub fn web_search_detail(
        query: &Option<String>,
        queries: &Option<Vec<String>>,
    ) -> String {
        query.clone().unwrap_or_else(|| {
            queries
                .as_ref()
                .and_then(|q| q.first())
                .cloned()
                .unwrap_or_default()
        })
    }
}

pub mod skills {
    pub mod model {
        pub use galaxy_code_core_skills::model::*;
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
    impl OtelProvider {
        pub fn logger_layer<S>(&self) -> Option<Box<dyn tracing_subscriber::Layer<S> + Send + Sync>>
        where S: tracing::Subscriber {
            None
        }
        pub fn tracing_layer<S>(&self) -> Option<Box<dyn tracing_subscriber::Layer<S> + Send + Sync>>
        where S: tracing::Subscriber {
            None
        }
    }
}

pub use galaxy_code_features::Feature;
pub use galaxy_code_features::FEATURES;
pub mod file_watcher {
    pub struct FileWatcherEvent;
}
pub use file_watcher::FileWatcherEvent;

pub mod personality_migration {
    use std::path::Path;
    pub async fn maybe_migrate_personality(
        _home: &Path,
        _toml: &galaxy_code_config::ConfigToml,
    ) -> Result<(), String> {
        Ok(())
    }
}
