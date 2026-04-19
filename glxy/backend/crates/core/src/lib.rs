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
    pub use galaxy_code_plugin::PluginCapabilitySummary;
    pub use galaxy_code_plugin::AppConnectorId;
    pub use galaxy_code_plugin::PluginsManager;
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

// Re-exports from other crates that TUI code imports via galaxy_code_core::.
pub use galaxy_code_rollout::find_thread_name_by_id;
pub use galaxy_code_rollout::find_thread_names_by_ids;
pub use galaxy_code_rollout::list::Cursor;
pub use galaxy_code_rollout::list::ThreadItem;
pub use galaxy_code_rollout::list::ThreadSortKey;
pub use galaxy_code_rollout::list::ThreadsPage;
pub use galaxy_code_rollout::list::read_session_meta_line;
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
