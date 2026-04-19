// Forbid accidental stdout/stderr writes in the *library* portion of the TUI.
// The standalone `galaxy-code-tui` binary prints a short help message before the
// alternate‑screen mode starts; that file opts‑out locally via `allow`.
#![deny(clippy::print_stdout, clippy::print_stderr)]
#![deny(clippy::disallowed_methods)]
use acp_session::AcpSession;
use app::App;
pub use app::AppExitInfo;
pub use app::ExitReason;
use color_eyre::eyre::WrapErr;
use cwd_prompt::CwdPromptAction;
use galaxy_code_acp_client::AcpClient;
use galaxy_code_acp_client::DEFAULT_IN_PROCESS_CHANNEL_CAPACITY;
use galaxy_code_acp_client::GooseAcpClient;
use galaxy_code_acp_client::GooseAcpConnectArgs;
use galaxy_code_acp_protocol::Thread as AcpThread;
use galaxy_code_acp_protocol::ThreadListParams;
use galaxy_code_acp_protocol::ThreadSortKey as AcpThreadSortKey;
use galaxy_code_acp_protocol::ThreadSourceKind;

use galaxy_code_core::config::Config;
use galaxy_code_core::read_session_meta_line;
use galaxy_code_protocol::ThreadId;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use galaxy_code_protocol::config_types::AltScreenMode;
use galaxy_code_protocol::protocol::AskForApproval;
use galaxy_code_terminal_detection::terminal_info;
use std::fs::OpenOptions;
use std::path::Path;
use std::path::PathBuf;
use tracing::error;
use tracing::warn;
use tracing_appender::non_blocking;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;
use uuid::Uuid;

mod acp_approval_conversions;
mod acp_session;
mod additional_dirs;
mod app;
mod app_backtrack;
mod app_command;
mod app_event;
mod app_event_sender;
mod ascii_animation;
#[cfg(not(target_os = "linux"))]
mod audio_device;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
mod audio_device {
    use crate::app_event::RealtimeAudioDeviceKind;

    pub(crate) fn list_realtime_audio_device_names(
        kind: RealtimeAudioDeviceKind,
    ) -> Result<Vec<String>, String> {
        Err(format!(
            "Failed to load realtime {} devices: voice input is unavailable in this build",
            kind.noun()
        ))
    }
}
mod bottom_pane;
mod chatwidget;
mod cli;
mod clipboard_paste;
mod clipboard_text;
mod collaboration_modes;
mod color;
pub mod custom_terminal;
mod cwd_prompt;
mod diff_render;
mod exec_cell;
mod exec_command;
mod external_editor;
mod frames;
mod get_git_diff;
mod history_cell;
mod hyperlink;
pub mod insert_history;
mod key_hint;
mod line_truncation;
pub mod live_wrap;
mod markdown;
mod markdown_render;
mod markdown_stream;
mod mention_codec;
mod model_migration;
mod multi_agents;
mod notifications;
mod pager_overlay;
pub mod public_widgets;
mod render;
mod resume_picker;
mod selection_list;
mod shimmer;
mod slash_command;
mod status;
mod status_indicator_widget;
mod streaming;
mod style;
mod terminal_palette;
mod terminal_title;
mod text_formatting;
mod theme_picker;
mod tooltips;
mod tui;
mod ui_consts;
pub mod update_action;
mod updates;
mod version;
#[cfg(not(target_os = "linux"))]
mod voice;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
mod voice {
    use crate::app_event_sender::AppEventSender;
    use galaxy_code_core::config::Config;
    use galaxy_code_protocol::protocol::RealtimeAudioFrame;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicU16;

    pub struct VoiceCapture;

    pub(crate) struct RecordingMeterState;

    pub(crate) struct RealtimeAudioPlayer;

    impl VoiceCapture {
        pub fn start_realtime(_config: &Config, _tx: AppEventSender) -> Result<Self, String> {
            Err("voice input is unavailable in this build".to_string())
        }

        pub fn stop(self) {}

        pub fn stopped_flag(&self) -> Arc<AtomicBool> {
            Arc::new(AtomicBool::new(true))
        }

        pub fn last_peak_arc(&self) -> Arc<AtomicU16> {
            Arc::new(AtomicU16::new(0))
        }
    }

    impl RecordingMeterState {
        pub(crate) fn new() -> Self {
            Self
        }

        pub(crate) fn next_text(&mut self, _peak: u16) -> String {
            "⠤⠤⠤⠤".to_string()
        }
    }

    impl RealtimeAudioPlayer {
        pub(crate) fn start(_config: &Config) -> Result<Self, String> {
            Err("voice output is unavailable in this build".to_string())
        }

        pub(crate) fn enqueue_frame(&self, _frame: &RealtimeAudioFrame) -> Result<(), String> {
            Err("voice output is unavailable in this build".to_string())
        }

        pub(crate) fn clear(&self) {}
    }
}

mod wrapping;

#[cfg(test)]
pub mod test_backend;
#[cfg(test)]
pub(crate) mod test_support;

use crate::tui::Tui;
pub use cli::Cli;
use galaxy_code_arg0::Arg0DispatchPaths;
pub use markdown_render::render_markdown_text;
pub use public_widgets::composer_input::ComposerAction;
pub use public_widgets::composer_input::ComposerInput;
// (tests access modules directly within the crate)

async fn connect_glxy_backend(socket_path: PathBuf) -> color_eyre::Result<AcpClient> {
    let app_server = GooseAcpClient::connect(GooseAcpConnectArgs {
        socket_path,
        client_name: "galaxy-code-tui".to_string(),
        client_version: env!("CARGO_PKG_VERSION").to_string(),
        channel_capacity: DEFAULT_IN_PROCESS_CHANNEL_CAPACITY,
    })
    .await
    .wrap_err("failed to connect to glxy backend")?;
    Ok(AcpClient::Goose(app_server))
}

pub(crate) async fn start_acp_backend_for_picker(
    config: &Config,
    socket_path: PathBuf,
) -> color_eyre::Result<AcpSession> {
    let _ = config;
    let app_server = connect_glxy_backend(socket_path).await?;
    Ok(AcpSession::new(app_server))
}

#[cfg(test)]
pub(crate) async fn start_embedded_acp_backend_for_picker(
    config: &Config,
) -> color_eyre::Result<AcpSession> {
    start_acp_backend_for_picker(config, PathBuf::from("/tmp/goose.sock")).await
}

async fn shutdown_acp_backend_if_present(app_server: Option<AcpSession>) {
    if let Some(app_server) = app_server
        && let Err(err) = app_server.shutdown().await
    {
        warn!(%err, "Failed to shut down temporary embedded app server");
    }
}

fn session_target_from_acp_thread(thread: AcpThread) -> Option<resume_picker::SessionTarget> {
    match ThreadId::from_string(&thread.id) {
        Ok(thread_id) => Some(resume_picker::SessionTarget {
            path: thread.path,
            thread_id,
        }),
        Err(err) => {
            warn!(
                thread_id = thread.id,
                %err,
                "Ignoring ACP thread with invalid thread id during TUI session lookup"
            );
            None
        }
    }
}

async fn lookup_session_target_by_name_via_acp(
    acp_session: &mut AcpSession,
    name: &str,
) -> color_eyre::Result<Option<resume_picker::SessionTarget>> {
    let mut cursor = None;
    loop {
        let response = acp_session
            .thread_list(ThreadListParams {
                cursor: cursor.clone(),
                limit: Some(100),
                sort_key: Some(AcpThreadSortKey::UpdatedAt),
                model_providers: None,
                source_kinds: Some(vec![ThreadSourceKind::Cli, ThreadSourceKind::VsCode]),
                archived: Some(false),
                cwd: None,
                // Thread names are hydrated after `thread/list` resolves rollout metadata, so
                // name-based resume must scan the filtered list client-side instead of relying on
                // the backend search index.
                search_term: None,
            })
            .await?;
        if let Some(thread) = response
            .data
            .into_iter()
            .find(|thread| thread.name.as_deref() == Some(name))
        {
            return Ok(session_target_from_acp_thread(thread));
        }
        if response.next_cursor.is_none() {
            return Ok(None);
        }
        cursor = response.next_cursor;
    }
}

async fn lookup_session_target_via_acp(
    acp_session: &mut AcpSession,
    id_or_name: &str,
) -> color_eyre::Result<Option<resume_picker::SessionTarget>> {
    if Uuid::parse_str(id_or_name).is_ok() {
        let thread_id = match ThreadId::from_string(id_or_name) {
            Ok(thread_id) => thread_id,
            Err(err) => {
                warn!(
                    session = id_or_name,
                    %err,
                    "Failed to parse session id during TUI lookup"
                );
                return Ok(None);
            }
        };
        return match acp_session
            .thread_read(thread_id, /*include_turns*/ false)
            .await
        {
            Ok(thread) => Ok(session_target_from_acp_thread(thread)),
            Err(err) => {
                warn!(
                    session = id_or_name,
                    %err,
                    "thread/read failed during TUI session lookup"
                );
                Ok(None)
            }
        };
    }

    lookup_session_target_by_name_via_acp(acp_session, id_or_name).await
}

async fn lookup_latest_session_target_via_acp(
    acp_session: &mut AcpSession,
    config: &Config,
    cwd_filter: Option<&Path>,
    include_non_interactive: bool,
) -> color_eyre::Result<Option<resume_picker::SessionTarget>> {
    let response = acp_session
        .thread_list(latest_session_lookup_params(
            acp_session.is_remote(),
            config,
            cwd_filter,
            include_non_interactive,
        ))
        .await?;
    Ok(response
        .data
        .into_iter()
        .find_map(session_target_from_acp_thread))
}

fn latest_session_lookup_params(
    is_remote: bool,
    config: &Config,
    cwd_filter: Option<&Path>,
    include_non_interactive: bool,
) -> ThreadListParams {
    ThreadListParams {
        cursor: None,
        limit: Some(1),
        sort_key: Some(AcpThreadSortKey::UpdatedAt),
        model_providers: if is_remote {
            None
        } else {
            Some(vec![config.model_provider_id.clone()])
        },
        source_kinds: (!include_non_interactive)
            .then_some(vec![ThreadSourceKind::Cli, ThreadSourceKind::VsCode]),
        archived: Some(false),
        cwd: cwd_filter.map(|cwd| cwd.to_string_lossy().to_string()),
        search_term: None,
    }
}

fn config_cwd_for_goose_backend(_cwd: Option<&Path>) -> std::io::Result<AbsolutePathBuf> {
    AbsolutePathBuf::current_dir()
}

fn latest_session_cwd_filter<'a>(
    remote_mode: bool,
    remote_cwd_override: Option<&'a Path>,
    config: &'a Config,
    show_all: bool,
) -> Option<&'a Path> {
    if show_all {
        return None;
    }

    if remote_mode {
        remote_cwd_override
    } else {
        Some(config.cwd.as_path())
    }
}

pub async fn run_main(
    cli: Cli,
    _arg0_paths: Arg0DispatchPaths,
    glxy_socket: Option<String>,
) -> std::io::Result<AppExitInfo> {
    let glxy_socket_path = glxy_socket.as_ref().map(PathBuf::from).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "glxy requires --glxy-socket to connect to the backend",
        )
    })?;
    let remote_cwd_override = cli.cwd.clone();

    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    #[allow(clippy::print_stderr)]
    let config = match Config::load(cwd) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("Error loading configuration: {err}");
            std::process::exit(1);
        }
    };

    let log_dir = config.galaxy_code_home.join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let mut log_file_opts = OpenOptions::new();
    log_file_opts.create(true).append(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        log_file_opts.mode(0o600);
    }

    let log_file = log_file_opts.open(log_dir.join("galaxy-code-tui.log"))?;
    let (non_blocking, _guard) = non_blocking(log_file);

    let env_filter = || {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new("galaxy_code_tui=info")
        })
    };

    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(non_blocking)
        .with_target(true)
        .with_ansi(false)
        .with_span_events(
            tracing_subscriber::fmt::format::FmtSpan::NEW
                | tracing_subscriber::fmt::format::FmtSpan::CLOSE,
        )
        .with_filter(env_filter());

    let _ = tracing_subscriber::registry()
        .with(file_layer)
        .try_init();

    run_ratatui_app(
        cli,
        remote_cwd_override,
        config,
        Some(glxy_socket_path),
    )
    .await
    .map_err(|err| std::io::Error::other(err.to_string()))
}

async fn run_ratatui_app(
    cli: Cli,
    remote_cwd_override: Option<PathBuf>,
    initial_config: Config,
    glxy_socket: Option<PathBuf>,
) -> color_eyre::Result<AppExitInfo> {
    let remote_mode = true; // Always true — only goose backend exists
    color_eyre::install()?;

    // Forward panic reports through tracing so they appear in the UI status
    // line, but do not swallow the default/color-eyre panic handler.
    // Chain to the previous hook so users still get a rich panic report
    // (including backtraces) after we restore the terminal.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("panic: {info}");
        prev_hook(info);
    }));
    let mut terminal = tui::init()?;
    terminal.clear()?;

    let mut tui = Tui::new(terminal);
    let mut terminal_restore_guard = TerminalRestoreGuard::new();

    let config = initial_config;

    let mut missing_session_exit = |id_str: &str, action: &str| {
        error!("Error finding conversation path: {id_str}");
        terminal_restore_guard.restore_silently();
        let _ = tui.terminal.clear();
        Ok(AppExitInfo {
            token_usage: galaxy_code_protocol::protocol::TokenUsage::default(),
            thread_id: None,
            thread_name: None,
            update_action: None,
            exit_reason: ExitReason::Fatal(format!(
                "No saved session found with ID {id_str}. Run `glxy {action}` without an ID to choose from existing sessions."
            )),
        })
    };

    let needs_session_lookup = cli.resume_last
        || cli.fork_last
        || cli.resume_session_id.is_some()
        || cli.fork_session_id.is_some()
        || cli.resume_picker
        || cli.fork_picker;
    let glxy_socket_path = glxy_socket.clone().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "glxy requires --glxy-socket to connect to the backend",
        )
    })?;
    let mut session_lookup_session = if needs_session_lookup {
        Some(
            AcpSession::new(connect_glxy_backend(glxy_socket_path.clone()).await?)
                .with_remote_cwd_override(remote_cwd_override.clone()),
        )
    } else {
        None
    };

    let use_fork = cli.fork_picker || cli.fork_last || cli.fork_session_id.is_some();
    let session_selection = if use_fork {
        if let Some(id_str) = cli.fork_session_id.as_deref() {
            let Some(acp_session) = session_lookup_session.as_mut() else {
                unreachable!("session lookup ACP session should be initialized for --fork <id>");
            };
            match lookup_session_target_via_acp(acp_session, id_str).await? {
                Some(target_session) => resume_picker::SessionSelection::Fork(target_session),
                None => {
                    shutdown_acp_backend_if_present(session_lookup_session.take()).await;
                    return missing_session_exit(id_str, "fork");
                }
            }
        } else if cli.fork_last {
            let filter_cwd = if remote_mode {
                latest_session_cwd_filter(
                    remote_mode,
                    remote_cwd_override.as_deref(),
                    &config,
                    cli.fork_show_all,
                )
            } else {
                None
            };
            let Some(acp_session) = session_lookup_session.as_mut() else {
                unreachable!("session lookup ACP session should be initialized for --fork --last");
            };
            match lookup_latest_session_target_via_acp(
                acp_session,
                &config,
                filter_cwd,
                /*include_non_interactive*/ false,
            )
            .await?
            {
                Some(target_session) => resume_picker::SessionSelection::Fork(target_session),
                None => resume_picker::SessionSelection::StartFresh,
            }
        } else if cli.fork_picker {
            let Some(acp_session) = session_lookup_session.take() else {
                unreachable!("session lookup ACP session should be initialized for --fork picker");
            };
            match resume_picker::run_fork_picker_with_acp(
                &mut tui,
                &config,
                cli.fork_show_all,
                acp_session,
            )
            .await?
            {
                resume_picker::SessionSelection::Exit => {
                    terminal_restore_guard.restore_silently();
                    
                    return Ok(AppExitInfo {
                        token_usage: galaxy_code_protocol::protocol::TokenUsage::default(),
                        thread_id: None,
                        thread_name: None,
                        update_action: None,
                        exit_reason: ExitReason::UserRequested,
                    });
                }
                other => other,
            }
        } else {
            resume_picker::SessionSelection::StartFresh
        }
    } else if let Some(id_str) = cli.resume_session_id.as_deref() {
        let Some(acp_session) = session_lookup_session.as_mut() else {
            unreachable!("session lookup ACP session should be initialized for --resume <id>");
        };
        match lookup_session_target_via_acp(acp_session, id_str).await? {
            Some(target_session) => resume_picker::SessionSelection::Resume(target_session),
            None => {
                shutdown_acp_backend_if_present(session_lookup_session.take()).await;
                return missing_session_exit(id_str, "resume");
            }
        }
    } else if cli.resume_last {
        let filter_cwd = latest_session_cwd_filter(
            remote_mode,
            remote_cwd_override.as_deref(),
            &config,
            cli.resume_show_all,
        );
        let Some(acp_session) = session_lookup_session.as_mut() else {
            unreachable!("session lookup ACP session should be initialized for --resume --last");
        };
        match lookup_latest_session_target_via_acp(
            acp_session,
            &config,
            filter_cwd,
            cli.resume_include_non_interactive,
        )
        .await?
        {
            Some(target_session) => resume_picker::SessionSelection::Resume(target_session),
            None => resume_picker::SessionSelection::StartFresh,
        }
    } else if cli.resume_picker {
        let Some(acp_session) = session_lookup_session.take() else {
            unreachable!("session lookup ACP session should be initialized for --resume picker");
        };
        match resume_picker::run_resume_picker_with_acp(
            &mut tui,
            &config,
            cli.resume_show_all,
            cli.resume_include_non_interactive,
            acp_session,
        )
        .await?
        {
            resume_picker::SessionSelection::Exit => {
                terminal_restore_guard.restore_silently();
                
                return Ok(AppExitInfo {
                    token_usage: galaxy_code_protocol::protocol::TokenUsage::default(),
                    thread_id: None,
                    thread_name: None,
                    update_action: None,
                    exit_reason: ExitReason::UserRequested,
                });
            }
            other => other,
        }
    } else {
        resume_picker::SessionSelection::StartFresh
    };
    shutdown_acp_backend_if_present(session_lookup_session.take()).await;

    let current_cwd = config.cwd.clone();
    let allow_prompt = !remote_mode && cli.cwd.is_none();
    let action_and_target_session_if_resume_or_fork = match &session_selection {
        resume_picker::SessionSelection::Resume(target_session) => {
            Some((CwdPromptAction::Resume, target_session))
        }
        resume_picker::SessionSelection::Fork(target_session) => {
            Some((CwdPromptAction::Fork, target_session))
        }
        _ => None,
    };
    let fallback_cwd = match action_and_target_session_if_resume_or_fork {
        Some((action, target_session)) => {
            if remote_mode {
                Some(current_cwd.to_path_buf())
            } else {
                match resolve_cwd_for_resume_or_fork(
                    &mut tui,
                    &config,
                    &current_cwd,
                    target_session.thread_id,
                    target_session.path.as_deref(),
                    action,
                    allow_prompt,
                )
                .await?
                {
                    ResolveCwdOutcome::Continue(cwd) => cwd,
                    ResolveCwdOutcome::Exit => {
                        terminal_restore_guard.restore_silently();
                        
                        return Ok(AppExitInfo {
                            token_usage: galaxy_code_protocol::protocol::TokenUsage::default(),
                            thread_id: None,
                            thread_name: None,
                            update_action: None,
                            exit_reason: ExitReason::UserRequested,
                        });
                    }
                }
            }
        }
        None => None,
    };

    // Configure syntax highlighting theme from the final config.
    let _ = crate::render::highlight::set_theme_override(
        config.tui_theme.clone(),
        galaxy_code_utils_home_dir::find_galaxy_code_home().ok(),
    );

    let Cli {
        prompt,
        images,
        no_alt_screen,
        ..
    } = cli;

    let use_alt_screen = determine_alt_screen_mode(no_alt_screen, AltScreenMode::Auto);
    tui.set_alt_screen_enabled(use_alt_screen);
    let app_server = match connect_glxy_backend(glxy_socket_path).await {
        Ok(app_server) => app_server,
        Err(err) => {
            terminal_restore_guard.restore_silently();
            return Err(err);
        }
    };

    let app_result = App::run(
        &mut tui,
        AcpSession::new(app_server).with_remote_cwd_override(remote_cwd_override),
        config,
        prompt,
        images,
        session_selection,
        glxy_socket,
    )
    .await;

    terminal_restore_guard.restore_silently();
    app_result
}

pub(crate) async fn resolve_session_thread_id(
    path: &Path,
    id_str_if_uuid: Option<&str>,
) -> Option<ThreadId> {
    match id_str_if_uuid {
        Some(id_str) => ThreadId::from_string(id_str).ok(),
        None => read_session_meta_line(path)
            .await
            .ok()
            .map(|meta_line| meta_line.meta.id),
    }
}

pub(crate) fn cwds_differ(current_cwd: &Path, session_cwd: &Path) -> bool {
    match (
        galaxy_code_utils_path::normalize_for_path_comparison(current_cwd),
        galaxy_code_utils_path::normalize_for_path_comparison(session_cwd),
    ) {
        (Ok(current), Ok(session)) => current != session,
        _ => current_cwd != session_cwd,
    }
}

pub(crate) enum ResolveCwdOutcome {
    Continue(Option<PathBuf>),
    Exit,
}

pub(crate) async fn resolve_cwd_for_resume_or_fork(
    _tui: &mut Tui,
    _config: &Config,
    _current_cwd: &Path,
    _thread_id: ThreadId,
    _path: Option<&Path>,
    _action: CwdPromptAction,
    _allow_prompt: bool,
) -> color_eyre::Result<ResolveCwdOutcome> {
    // The session server owns the thread's cwd; the TUI no longer reads it
    // from local rollout files or SQLite. Return None so the caller falls
    // back to the current process cwd, while the backend will apply the
    // correct cwd when the thread is resumed/forked.
    Ok(ResolveCwdOutcome::Continue(None))
}

#[expect(
    clippy::print_stderr,
    reason = "TUI should no longer be displayed, so we can write to stderr."
)]
fn restore() {
    if let Err(err) = tui::restore() {
        eprintln!(
            "failed to restore terminal. Run `reset` or restart your terminal to recover: {err}"
        );
    }
}

struct TerminalRestoreGuard {
    active: bool,
}

impl TerminalRestoreGuard {
    fn new() -> Self {
        Self { active: true }
    }

    #[cfg_attr(debug_assertions, allow(dead_code))]
    fn restore(&mut self) -> color_eyre::Result<()> {
        if self.active {
            crate::tui::restore()?;
            self.active = false;
        }
        Ok(())
    }

    fn restore_silently(&mut self) {
        if self.active {
            restore();
            self.active = false;
        }
    }
}

impl Drop for TerminalRestoreGuard {
    fn drop(&mut self) {
        self.restore_silently();
    }
}

/// Determine whether to use the terminal's alternate screen buffer.
///
/// The alternate screen buffer provides a cleaner fullscreen experience without polluting
/// the terminal's scrollback history. However, it conflicts with terminal multiplexers like
/// Zellij that strictly follow the xterm spec, which disallows scrollback in alternate screen
/// buffers. Zellij intentionally disables scrollback in alternate screen mode (see
/// https://github.com/zellij-org/zellij/pull/1032) and offers no configuration option to
/// change this behavior.
///
/// This function implements a pragmatic workaround:
/// - If `--no-alt-screen` is explicitly passed, always disable alternate screen
/// - Otherwise, respect the `tui.alternate_screen` config setting:
///   - `always`: Use alternate screen everywhere (original behavior)
///   - `never`: Inline mode only, preserves scrollback
///   - `auto` (default): Auto-detect the terminal multiplexer and disable alternate screen
///     only in Zellij, enabling it everywhere else
fn determine_alt_screen_mode(no_alt_screen: bool, tui_alternate_screen: AltScreenMode) -> bool {
    if no_alt_screen {
        false
    } else {
        match tui_alternate_screen {
            AltScreenMode::Always => true,
            AltScreenMode::Never => false,
            AltScreenMode::Auto => {
                let terminal_info = terminal_info();
                !terminal_info.is_zellij()
            }
        }
    }
}




