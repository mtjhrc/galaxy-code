use crate::config::Config;
pub use galaxy_code_rollout::ARCHIVED_SESSIONS_SUBDIR;
pub use galaxy_code_rollout::INTERACTIVE_SESSION_SOURCES;
pub use galaxy_code_rollout::RolloutRecorder;
pub use galaxy_code_rollout::RolloutRecorderParams;
pub use galaxy_code_rollout::SESSIONS_SUBDIR;
pub use galaxy_code_rollout::SessionMeta;
pub use galaxy_code_rollout::append_thread_name;
pub use galaxy_code_rollout::find_archived_thread_path_by_id_str;
#[deprecated(note = "use find_thread_path_by_id_str")]
pub use galaxy_code_rollout::find_conversation_path_by_id_str;
pub use galaxy_code_rollout::find_thread_name_by_id;
pub use galaxy_code_rollout::find_thread_path_by_id_str;
pub use galaxy_code_rollout::find_thread_path_by_name_str;
pub use galaxy_code_rollout::rollout_date_parts;

impl galaxy_code_rollout::RolloutConfigView for Config {
    fn galaxy_code_home(&self) -> &std::path::Path {
        self.galaxy_code_home.as_path()
    }

    fn sqlite_home(&self) -> &std::path::Path {
        self.sqlite_home.as_path()
    }

    fn cwd(&self) -> &std::path::Path {
        self.cwd.as_path()
    }

    fn model_provider_id(&self) -> &str {
        self.model_provider_id.as_str()
    }

    fn generate_memories(&self) -> bool {
        self.memories.generate_memories
    }
}

pub mod list {
    pub use galaxy_code_rollout::list::*;
}

pub(crate) mod metadata {
    pub(crate) use galaxy_code_rollout::metadata::builder_from_items;
}

pub mod policy {
    pub use galaxy_code_rollout::policy::*;
}

pub mod recorder {
    pub use galaxy_code_rollout::recorder::*;
}

pub mod session_index {
    pub use galaxy_code_rollout::session_index::*;
}

pub(crate) use crate::session_rollout_init_error::map_session_init_error;

pub(crate) mod truncation {
    pub(crate) use crate::thread_rollout_truncation::*;
}
