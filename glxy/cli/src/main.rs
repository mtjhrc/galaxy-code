use clap::Args;
use clap::Parser;
use clap::Subcommand;
use galaxy_code_arg0::Arg0DispatchPaths;
use galaxy_code_arg0::arg0_dispatch_or_else;
use galaxy_code_tui::Cli;
use galaxy_code_tui::run_main;
use galaxy_code_utils_cli::CliConfigOverrides;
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
    /// Run the ACP backend over a Unix domain socket.
    Backend(BackendCli),
}

#[derive(Args, Debug)]
struct BackendCli {
    /// Listen on a Unix domain socket.
    #[arg(long = "socket", value_name = "PATH")]
    socket: PathBuf,

    /// Additional Goose builtins to enable.
    #[arg(long = "with-builtin", value_name = "NAME", value_delimiter = ',')]
    builtins: Vec<String>,
}

fn main() -> anyhow::Result<()> {
    arg0_dispatch_or_else(|arg0_paths: Arg0DispatchPaths| async move {
        let top_cli = TopCli::parse();

        match top_cli.command {
            Some(Command::Backend(backend)) => {
                goose_acp::server::run_socket(backend.socket, backend.builtins).await?;
                Ok(())
            }
            None => {
                let mut inner = top_cli.frontend;
                inner
                    .config_overrides
                    .raw_overrides
                    .splice(0..0, top_cli.config_overrides.raw_overrides);

                let goose_socket = inner
                    .goose_socket
                    .take()
                    .map(|path| path.to_string_lossy().into_owned());

                let exit_info = run_main(
                    inner,
                    arg0_paths,
                    galaxy_code_core::config_loader::LoaderOverrides::default(),
                    goose_socket,
                )
                .await?;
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
