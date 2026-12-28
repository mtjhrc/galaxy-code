use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use std::path::Path;
use std::path::PathBuf;

pub(crate) trait PathExt {
    fn abs(&self) -> AbsolutePathBuf;
}

impl PathExt for Path {
    fn abs(&self) -> AbsolutePathBuf {
        AbsolutePathBuf::try_from(self.to_path_buf())
            .unwrap_or_else(|_| panic!("path should already be absolute"))
    }
}

pub(crate) trait PathBufExt {
    fn abs(&self) -> AbsolutePathBuf;
}

impl PathBufExt for PathBuf {
    fn abs(&self) -> AbsolutePathBuf {
        self.as_path().abs()
    }
}

pub(crate) fn test_path_display(path: &str) -> String {
    Path::new(path).abs().display().to_string()
}

/// Construct a local session fixture without reading the user's tui_config.toml.
pub(crate) fn session_config(
    galaxy_code_home: PathBuf,
    cwd: PathBuf,
) -> galaxy_code_core::config::Config {
    galaxy_code_core::config::Config {
        config_dir: galaxy_code_home.clone(),
        galaxy_code_home,
        cwd,
        model: None,
        model_provider_id: "openai".to_string(),
        tui_theme: None,
        tui_terminal_title: None,
        tui_status_line: None,
        tui_alternate_screen: galaxy_code_protocol::config_types::AltScreenMode::Auto,
        tui_notifications: Default::default(),
        tui_notification_method: Default::default(),
        animations: true,
        show_tooltips: true,
        check_for_update_on_startup: true,
        disable_paste_burst: false,
        realtime_audio: Default::default(),
        permissions: Default::default(),
        features: Default::default(),
        approvals_reviewer: Default::default(),
        notices: Default::default(),
        config_layer_stack: Default::default(),
        model_availability_nux: Default::default(),
        mcp_servers: Default::default(),
        active_profile: None,
        feedback_enabled: false,
        startup_warnings: Default::default(),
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
    }
}
