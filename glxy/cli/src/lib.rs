// Minimal CLI lib - full rewrite needed
pub mod debug_sandbox {
    pub async fn run_command_under_landlock(
        _command: impl std::fmt::Debug,
        _sandbox_exe: Option<std::path::PathBuf>,
    ) -> anyhow::Result<()> {
        anyhow::bail!("landlock sandbox unimplemented - use Goose backend")
    }
}
