use clap::Args;
use clap::Parser;
use clap::Subcommand;
use galaxy_code_arg0::arg0_dispatch_or_else;
use galaxy_code_state::StateRuntime;
use galaxy_code_tui::Cli;
use galaxy_code_tui::run_main;
use galaxy_code_utils_home_dir::find_galaxy_code_home;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(version, about = None, long_about = None)]
struct TopCli {
    #[command(subcommand)]
    command: Option<Command>,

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

    /// Path to executors.toml config file. When omitted, the session server
    /// starts without executors. Configured server MCPs remain available.
    #[arg(long = "executors-config", value_name = "PATH")]
    executors_config: Option<PathBuf>,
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
    if let Some(result) = galaxy_code_executor::run_editor_if_requested() {
        return Ok(result?);
    }
    arg0_dispatch_or_else(|_| async move {
        let top_cli = TopCli::parse();

        match top_cli.command {
            Some(Command::Session(session)) => {
                if let Err(err) = glxy_cli::logging::setup_logging(Some("session")) {
                    eprintln!("Warning: Failed to initialize logging: {err}");
                }
                glxy_acp::transport::unix::run_socket(session.socket, session.executors_config)
                    .await?;
                Ok(())
            }
            Some(Command::Executor(executor)) => {
                if let Err(err) = glxy_cli::logging::setup_logging(Some("executor")) {
                    eprintln!("Warning: Failed to initialize logging: {err}");
                }
                galaxy_code_executor::run_main_with_listen_url(&executor.listen)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                Ok(())
            }
            Some(Command::Setup) => {
                if let Err(err) = glxy_cli::logging::setup_logging(None) {
                    eprintln!("Warning: Failed to initialize logging: {err}");
                }

                glxy_cli::configure::handle_configure().await
            }
            Some(Command::Debug(debug)) => match debug.command {
                DebugCommand::ClearMemories => clear_memories().await,
            },
            None => {
                let exit_info = run_main(top_cli.frontend).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_help_lists_the_supported_commands_and_options() {
        let help = TopCli::command()
            .name("glxy")
            .term_width(80)
            .render_long_help();
        let text = help.to_string();
        let lines = text.lines().map(str::trim_end).collect::<Vec<_>>();
        insta::assert_snapshot!(lines.join("\n"));
    }

    #[test]
    fn ignored_options_are_rejected() {
        for option in ["--sandbox", "--full-auto", "--config", "--search", "--oss"] {
            let error = TopCli::try_parse_from(["glxy", option]).unwrap_err();
            pretty_assertions::assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
        }
    }
}
