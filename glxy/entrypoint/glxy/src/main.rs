use clap::Args;
use clap::Parser;
use clap::Subcommand;
use galaxy_code_arg0::Arg0DispatchPaths;
use galaxy_code_arg0::arg0_dispatch_or_else;
use galaxy_code_state::StateRuntime;
use galaxy_code_tui::Cli;
use galaxy_code_tui::run_main;
use galaxy_code_utils_cli::CliConfigOverrides;
use galaxy_code_utils_home_dir::find_galaxy_code_home;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(version, about = None, long_about = None)]
struct TopCli {
    #[command(subcommand)]
    command: Option<Command>,

    #[clap(flatten)]
    config_overrides: CliConfigOverrides,

    #[clap(flatten)]
    frontend: Cli,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run the session server (LLM orchestration, sessions) over a Unix domain socket.
    Session(SessionCli),

    /// Run the executor (command execution + filesystem) over a socket.
    Executor(ExecutorCli),

    /// Run the interactive setup flow.
    Setup,

    /// Debug commands for local state.
    Debug(DebugCli),
}

#[derive(Args, Debug)]
struct SessionCli {
    /// Listen on a Unix domain socket.
    #[arg(long = "socket", value_name = "PATH")]
    socket: PathBuf,

    /// Connect to an executor on this Unix domain socket.
    #[arg(long = "executor-socket", value_name = "PATH")]
    executor_socket: Option<PathBuf>,

    /// Additional builtins to enable.
    #[arg(long = "with-builtin", value_name = "NAME", value_delimiter = ',')]
    builtins: Vec<String>,
}

#[derive(Args, Debug)]
struct ExecutorCli {
    /// Transport endpoint URL. Supported: `ws://IP:PORT`, `unix:///path`.
    #[arg(
        long = "listen",
        value_name = "URL",
        default_value = galaxy_code_executor::DEFAULT_LISTEN_URL
    )]
    listen: String,
}

#[derive(Args, Debug)]
struct DebugCli {
    #[command(subcommand)]
    command: DebugCommand,
}

#[derive(Subcommand, Debug)]
enum DebugCommand {
    /// Clear persisted memory state and memory files.
    ClearMemories,
}

async fn clear_memories() -> anyhow::Result<()> {
    let galaxy_code_home = find_galaxy_code_home()
        .map_err(|err| anyhow::anyhow!("failed to resolve GLXY_HOME: {err}"))?;
    let runtime = StateRuntime::init(galaxy_code_home.clone(), "glxy".to_string()).await?;
    runtime.reset_memory_data_for_fresh_start().await?;

    let memory_root = galaxy_code_home.join("memories");
    if tokio::fs::try_exists(&memory_root).await? {
        tokio::fs::remove_dir_all(&memory_root).await?;
    }

    println!("Cleared memory state");
    Ok(())
}

fn main() -> anyhow::Result<()> {
    arg0_dispatch_or_else(|arg0_paths: Arg0DispatchPaths| async move {
        let top_cli = TopCli::parse();

        match top_cli.command {
            Some(Command::Session(session)) => {
                if let Err(err) = goose_cli::logging::setup_logging(Some("session")) {
                    eprintln!("Warning: Failed to initialize logging: {err}");
                }
                goose_acp::server::run_socket(
                    session.socket,
                    session.builtins,
                    session.executor_socket,
                )
                .await?;
                Ok(())
            }
            Some(Command::Executor(executor)) => {
                if let Err(err) = goose_cli::logging::setup_logging(Some("executor")) {
                    eprintln!("Warning: Failed to initialize logging: {err}");
                }
                galaxy_code_executor::run_main_with_listen_url(&executor.listen)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                Ok(())
            }
            Some(Command::Setup) => {
                if let Err(err) = goose_cli::logging::setup_logging(None) {
                    eprintln!("Warning: Failed to initialize logging: {err}");
                }

                goose_cli::commands::configure::handle_configure().await
            }
            Some(Command::Debug(debug)) => match debug.command {
                DebugCommand::ClearMemories => clear_memories().await,
            },
            None => {
                let mut inner = top_cli.frontend;
                inner
                    .config_overrides
                    .raw_overrides
                    .splice(0..0, top_cli.config_overrides.raw_overrides);

                let glxy_socket = inner
                    .glxy_socket
                    .take()
                    .map(|path| path.to_string_lossy().into_owned());

                let exit_info = run_main(inner, arg0_paths, glxy_socket).await?;
                let token_usage = exit_info.token_usage;
                if !token_usage.is_zero() {
                    println!(
                        "{}",
                        galaxy_code_protocol::protocol::FinalOutput::from(token_usage),
                    );
                }
                Ok(())
            }
        }
    })
}
