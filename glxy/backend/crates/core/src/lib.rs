//! Root of the `galaxy-code-core` library.
//!
//! This crate provides configuration loading and utility types used by
//! the TUI frontend. The actual agent/session engine lives in the goose
//! backend.

#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod config;
pub mod config_loader;
pub mod connectors;
pub mod external_agent_config;
pub mod file_watcher;
mod flags;
pub mod instructions;
pub mod mention_syntax;
pub mod message_history;
pub mod utils;
pub use utils::path_utils;
pub mod personality_migration;
pub use galaxy_code_protocol::config_types::ModelProviderAuthInfo;
pub mod web_search;
pub mod windows_sandbox;
pub mod windows_sandbox_read_grants;
pub mod project_doc;
pub use file_watcher::FileWatcherEvent;
pub mod otel_init;

// Re-exports from galaxy-code-rollout for convenience.
pub use galaxy_code_rollout::find_thread_name_by_id;
pub use galaxy_code_rollout::find_thread_names_by_ids;
pub use galaxy_code_rollout::list::Cursor;
pub use galaxy_code_rollout::list::ThreadItem;
pub use galaxy_code_rollout::list::ThreadSortKey;
pub use galaxy_code_rollout::list::ThreadsPage;
pub use galaxy_code_rollout::list::read_session_meta_line;
