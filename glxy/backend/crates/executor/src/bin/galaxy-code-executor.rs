use clap::Parser;

#[derive(Debug, Parser)]
struct ExecServerArgs {
    /// Transport endpoint URL. Supported values: `ws://IP:PORT` (default).
    #[arg(
        long = "listen",
        value_name = "URL",
        default_value = galaxy_code_executor::DEFAULT_LISTEN_URL
    )]
    listen: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args = ExecServerArgs::parse();
    galaxy_code_executor::run_main_with_listen_url(&args.listen).await
}
