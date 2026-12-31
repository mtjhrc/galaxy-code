//! An isolated Galaxy Code installation: session server, optional executor
//! and TUI, all from the binary under test.

use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use tempfile::TempDir;
use tokio::process::Child;
use tokio::process::Command;

use crate::llm::Provider;
use crate::llm::Script;
use crate::llm::background_expectations;
use crate::llm::is_background;
use crate::mockserver::Mock;
use crate::process::die_with_parent;
use crate::process::wait_for_path;
use crate::request::ModelRequest;
use crate::tui::Tui;

const STARTUP: Duration = Duration::from_secs(30);

/// Everything a test needs from the runner.
pub struct Ctx {
    pub name: String,
    pub bin: PathBuf,
    pub mock: Mock,
}

/// Whether the session server gets an executor for shell and file tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Executor {
    None,
    Local,
    Ssh,
}

pub struct Galaxy {
    pub tui: Tui,
    pub mock: Mock,
    pub provider: Provider,
    /// The TUI's and executor's working directory.
    pub workspace: PathBuf,
    /// `HOME` of every process.
    pub home: PathBuf,
    session: Child,
    binary: PathBuf,
    _executor: Option<Child>,
    root: TempDir,
    shut_down: bool,
}

impl Galaxy {
    /// Starts the processes for `provider` and waits until the TUI is ready.
    pub async fn start(ctx: Ctx, provider: Provider, executor: Executor) -> Result<Self> {
        Self::launch(ctx, provider, executor, None).await
    }

    /// Like [`Galaxy::start`], with `toml` as the session server's
    /// `backend_config.toml`.
    pub async fn start_with_backend_config(
        ctx: Ctx,
        provider: Provider,
        executor: Executor,
        toml: &str,
    ) -> Result<Self> {
        Self::launch(ctx, provider, executor, Some(toml)).await
    }

    async fn launch(
        ctx: Ctx,
        provider: Provider,
        executor: Executor,
        backend_config: Option<&str>,
    ) -> Result<Self> {
        let root = tempfile::Builder::new().prefix("glxy-e2e-").tempdir()?;
        let dir = root.path();
        for sub in ["home", "config/galaxy", "workspace", "run"] {
            tokio::fs::create_dir_all(dir.join(sub)).await?;
        }
        let mut settings = provider.settings(ctx.mock.base_url());
        if let Some(extra) = backend_config {
            settings.push_str(extra);
        }
        let backend_path = if backend_config.is_some() {
            dir.join("custom-backend.toml")
        } else {
            dir.join("config/galaxy/backend_config.toml")
        };
        tokio::fs::write(&backend_path, settings).await?;
        tokio::fs::write(
            dir.join("config/galaxy/tui_config.toml"),
            "animations = false\nshow_tooltips = false\ndisable_paste_burst = true\n",
        )
        .await?;
        let workspace = dir.join("workspace");
        let run = dir.join("run");

        let mut executor_child = None;
        let mut session_args = vec![
            "session".to_string(),
            "--socket".to_string(),
            run.join("session.sock").display().to_string(),
        ];
        if backend_config.is_some() {
            session_args.extend([
                "--config".into(),
                backend_path.display().to_string(),
                "-c".into(),
                "tools.connect_mcp=false".into(),
            ]);
        }
        if executor == Executor::Local {
            let socket = run.join("executor.sock");
            let mut child = spawn(
                &ctx.bin,
                &[
                    "executor".to_string(),
                    format!("--listen=unix://{}", socket.display()),
                ],
                base_env(dir),
                &workspace,
                &dir.join("executor.log"),
            )?;
            wait_for_path(&socket, &mut child, STARTUP)
                .await
                .context("starting the executor")?;
            executor_child = Some(child);
        }

        let (models_path, models) = provider.models();
        ctx.mock.get_json(models_path, &models).await?;
        let completions = ctx.mock.path(&provider.completion_path());
        ctx.mock
            .upsert(background_expectations(provider, &completions))
            .await?;

        let mut session_env = base_env(dir);
        // Old implicit overrides must not change the provider, model or endpoint.
        session_env.push(("GLXY_PROVIDER".into(), "missing-provider".into()));
        session_env.push(("OPENAI_HOST".into(), "http://127.0.0.1:9".into()));
        session_env.push(("E2E_MOCK_KEY".into(), "e2e-fake-key".into()));
        let socket = run.join("session.sock");

        if executor == Executor::Ssh {
            use std::os::unix::fs::PermissionsExt;
            let ssh = run.join("ssh");
            tokio::fs::write(&ssh, include_str!("scenarios/ssh.py")).await?;
            tokio::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).await?;
            let (_, path) = session_env
                .iter_mut()
                .find(|(k, _)| k == "PATH")
                .context("missing PATH")?;
            *path = format!("{}:{path}", run.display());
        }
        let mut session = spawn(
            &ctx.bin,
            &session_args,
            session_env,
            &workspace,
            &dir.join("session.log"),
        )?;
        wait_for_path(&socket, &mut session, STARTUP)
            .await
            .context("starting the session server")?;

        let tui_env = base_env(dir);
        let tui = Tui::launch(
            &ctx.name,
            &ctx.bin,
            vec![format!("--glxy-socket={}", socket.display())],
            tui_env,
            &workspace,
        )
        .await?;
        // The footer shows the context window once the session is configured,
        // and only then does the composer accept input.
        tui.wait_for("% left").await?;
        if executor == Executor::Local {
            let socket = run.join("executor.sock");
            tui.submit(&format!("/connect local unix://{}", socket.display()))
                .await?;
            tui.wait_for("Connected executor 'local'.").await?;
        }

        Ok(Self {
            tui,
            mock: ctx.mock,
            provider,
            workspace,
            home: dir.join("home"),
            session,
            binary: ctx.bin,
            _executor: executor_child,
            root,
            shut_down: false,
        })
    }

    /// Replace the entire frontend while retaining the same server.
    pub async fn replace_tui(&mut self) -> Result<()> {
        self.tui.close().await?;
        let root = self.root.path();
        self.tui = Tui::launch(
            "replacement",
            &self.binary,
            vec![format!(
                "--glxy-socket={}",
                root.join("run/session.sock").display()
            )],
            base_env(root),
            &self.workspace,
        )
        .await?;
        self.tui.wait_for("% left").await
    }

    /// Registers the model's side of the conversation.
    pub async fn script(&self, script: Script) -> Result<()> {
        let path = self.mock.path(&self.provider.completion_path());
        self.mock
            .upsert(script.expectations(self.provider, &path))
            .await
    }

    /// Conversation requests the model received, oldest first. Background
    /// requests such as titles are left out.
    pub async fn model_requests(&self) -> Result<Vec<ModelRequest>> {
        let requests = self.completion_requests().await?;
        Ok(requests
            .into_iter()
            .filter(|request| !is_background(&request.body.to_string()))
            .collect())
    }

    /// Background requests such as titles and tool summaries, oldest first.
    pub async fn background_requests(&self) -> Result<Vec<ModelRequest>> {
        let requests = self.completion_requests().await?;
        Ok(requests
            .into_iter()
            .filter(|request| is_background(&request.body.to_string()))
            .collect())
    }

    async fn completion_requests(&self) -> Result<Vec<ModelRequest>> {
        let path = self.mock.path(&self.provider.completion_path());
        let mut requests = Vec::new();
        for request in self.mock.requests().await? {
            if request.path.as_deref() == Some(path.as_str()) {
                requests.push(ModelRequest::parse(self.provider, &request)?);
            }
        }
        Ok(requests)
    }

    /// Accepts the pending approval prompt.
    pub async fn approve(&self) -> Result<()> {
        const PROMPT: &str = "Yes, proceed (y)";
        self.tui.wait_for(PROMPT).await?;
        self.tui.press("y").await?;
        // A following approval must not match this prompt.
        self.tui.wait_gone(PROMPT).await
    }

    /// The conversation below the header and above the composer, with the
    /// temporary workspace path replaced by `[WORKSPACE]`.
    pub async fn transcript(&self) -> Result<String> {
        let screen = self.tui.screen().await?;
        let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
        let start = lines
            .iter()
            .position(|line| line.starts_with('╰'))
            .context("no session header on screen")?;
        let composer = lines
            .iter()
            .rposition(|line| line.starts_with('›'))
            .context("no composer on screen")?;
        let transcript = lines[start + 1..composer].join("\n").trim().to_string();
        Ok(transcript.replace(&self.workspace.display().to_string(), "[WORKSPACE]"))
    }

    /// Closing the frontend leaves the server alive until explicit shutdown.
    pub async fn shutdown(mut self) -> Result<()> {
        self.tui.close().await?;
        anyhow::ensure!(self.session.try_wait()?.is_none(), "server exited with TUI");
        let pid = self.session.id().context("missing session pid")?;
        // SAFETY: this is our own unreaped child process.
        if unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let status = tokio::time::timeout(STARTUP, self.session.wait())
            .await
            .context("session server did not exit after SIGTERM")??;
        anyhow::ensure!(status.success(), "session server exited with {status}");
        self.mock.clear().await?;
        self.shut_down = true;
        Ok(())
    }
}

impl Drop for Galaxy {
    /// Child processes die with their handles. A test that did not reach
    /// `shutdown` failed, so its logs and state are kept for inspection.
    fn drop(&mut self) {
        if !self.shut_down {
            self.root.disable_cleanup(true);
            eprintln!("kept logs and state in {}", self.root.path().display());
        }
    }
}

/// The environment every glxy process starts from: nothing inherited except
/// `PATH`, all state under the test's temporary directory, and HTTP(S)
/// egress routed to a closed port so only loopback hosts are reachable.
fn base_env(dir: &Path) -> Vec<(String, String)> {
    let blackhole = "http://127.0.0.1:9".to_string();
    let mut env = vec![
        ("HOME", dir.join("home").display().to_string()),
        ("XDG_CONFIG_HOME", dir.join("config").display().to_string()),
        ("LANG", "C.UTF-8".to_string()),
        ("HTTP_PROXY", blackhole.clone()),
        ("HTTPS_PROXY", blackhole.clone()),
        ("ALL_PROXY", blackhole),
        ("NO_PROXY", "127.0.0.1,localhost".to_string()),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        env.push(("PATH", path.to_string_lossy().into_owned()));
    }
    env.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn spawn(
    bin: &Path,
    args: &[String],
    env: Vec<(String, String)>,
    cwd: &Path,
    log: &Path,
) -> Result<Child> {
    let log = std::fs::File::create(log)?;
    let mut command = std::process::Command::new(bin);
    command
        .args(args)
        .env_clear()
        .envs(env)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    die_with_parent(&mut command);
    let mut command = Command::from(command);
    command.kill_on_drop(true);
    Ok(command.spawn()?)
}
