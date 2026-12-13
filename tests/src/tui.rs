//! The glxy TUI in a headless terminal.
//!
//! `tui_test` is blocking, so each call runs on Tokio's blocking pool.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use tui_test::LocatorExpectOptions;
use tui_test::OpenOptions;
use tui_test::Operation;
use tui_test::OperationResult;
use tui_test::RunOptions;
use tui_test::Session;
use tui_test::TuiTestError;

pub const COLS: u16 = 120;
pub const ROWS: u16 = 40;

/// How long to wait for text to appear. Generous because the debug binary is slow.
const WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visibility {
    Shown,
    Gone,
}

pub struct Tui {
    session: Session,
}

impl Tui {
    /// Runs `program` in a fresh PTY with exactly the environment in `env`.
    pub async fn launch(
        name: &str,
        program: &Path,
        args: Vec<String>,
        env: Vec<(String, String)>,
        cwd: &Path,
    ) -> Result<Self> {
        // tui_test adds to the runner's environment. `env -i` starts from an
        // empty one, so the TUI sees no developer settings or credentials.
        let mut env_args = vec!["-i".to_string()];
        env_args.extend(env.into_iter().map(|(k, v)| format!("{k}={v}")));
        env_args.push("TERM=xterm-256color".to_string());
        env_args.push(program.display().to_string());
        env_args.extend(args);

        let defaults = OpenOptions::default();
        let options = RunOptions {
            program: "env".to_string(),
            args: env_args,
            cols: COLS,
            rows: ROWS,
            cwd: Some(cwd.display().to_string()),
            env: Vec::new(),
            // Tests wait for specific text instead.
            wait_ready: Some(false),
            restart: false,
            backend: defaults.backend,
            profile: defaults.profile,
            timeouts: defaults.timeouts,
            recording: defaults.recording,
            style: defaults.style,
        };
        let session = Session::new(name);
        let tui = Self { session };
        tui.blocking(move |s| s.run(options).map(drop))
            .await
            .context("starting the TUI")?;
        Ok(tui)
    }

    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Session) -> Result<T, TuiTestError> + Send + 'static,
    ) -> Result<T> {
        let session = self.session.clone();
        Ok(tokio::task::spawn_blocking(move || f(&session)).await??)
    }

    async fn execute(&self, operation: Operation) -> Result<OperationResult> {
        self.blocking(move |s| s.execute(operation)).await
    }

    /// The visible screen as text.
    pub async fn screen(&self) -> Result<String> {
        match self.execute(Operation::Text { full: false }).await? {
            OperationResult::Text(text) => Ok(text),
            other => anyhow::bail!("unexpected screen result: {other:?}"),
        }
    }

    /// Waits until `text` is on screen.
    pub async fn wait_for(&self, text: &str) -> Result<()> {
        self.expect(text, Visibility::Shown).await
    }

    /// Waits until `text` is no longer on screen.
    pub async fn wait_gone(&self, text: &str) -> Result<()> {
        self.expect(text, Visibility::Gone).await
    }

    async fn expect(&self, text: &str, visibility: Visibility) -> Result<()> {
        let selector = text.to_string();
        let options = LocatorExpectOptions {
            not: visibility == Visibility::Gone,
            timeout_ms: Some(WAIT.as_millis() as u64),
        };
        let result = self
            .blocking(move |s| s.get_by_text(selector.as_str()).expect_with(options))
            .await;
        if let Err(err) = result {
            let screen = self.screen().await?;
            return Err(err.context(format!(
                "waiting for {text:?} to be {visibility:?}; screen:\n{screen}"
            )));
        }
        Ok(())
    }

    /// Types `text` without submitting it.
    pub async fn type_text(&self, text: &str) -> Result<()> {
        let data = text.to_string();
        self.execute(Operation::Write { data }).await.map(drop)
    }

    /// Presses keys such as `"Enter"` or `"Ctrl+C"`.
    pub async fn press(&self, key: &str) -> Result<()> {
        let keys = vec![key.to_string()];
        self.execute(Operation::Key {
            keys,
            action: Default::default(),
        })
        .await
        .map(drop)
    }

    /// Types a prompt, waits for the composer to show it, then submits it.
    pub async fn submit(&self, prompt: &str) -> Result<()> {
        self.type_text(prompt).await?;
        self.wait_for(&format!("› {prompt}")).await?;
        self.press("Enter").await
    }

    /// Terminates the TUI and releases the terminal.
    pub async fn close(&self) -> Result<()> {
        self.blocking(Session::close).await
    }
}
