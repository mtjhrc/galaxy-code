//! End-to-end test runner for the `glxy` binary.
//!
//! Accepts the standard libtest arguments, e.g. a name filter, `--list`,
//! `--exact` and `--test-threads`.

mod galaxy;
mod llm;
mod mockserver;
mod process;
mod request;
mod scenarios;
mod tui;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use libtest_mimic::Arguments;
use libtest_mimic::Failed;
use libtest_mimic::Trial;
use tempfile::TempDir;

use crate::galaxy::Ctx;
use crate::mockserver::MockServer;
use crate::scenarios::Test;

/// Shared by all tests of one run.
struct Suite {
    bin: PathBuf,
    server: MockServer,
    logs: TempDir,
}

impl Suite {
    fn start() -> Result<Self> {
        let bin = match std::env::var_os("GLXY_E2E_BIN") {
            Some(bin) => PathBuf::from(bin),
            None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../glxy/target/debug/glxy"),
        };
        if !bin.is_file() {
            bail!(
                "{} does not exist; build it with `cargo build -p galaxy-code-cli` in glxy/ or set GLXY_E2E_BIN",
                bin.display()
            );
        }
        let cache = match (
            std::env::var_os("GLXY_E2E_CACHE"),
            std::env::var_os("XDG_CACHE_HOME"),
            std::env::var_os("HOME"),
        ) {
            (Some(dir), _, _) => PathBuf::from(dir),
            (None, Some(dir), _) => PathBuf::from(dir).join("glxy-e2e"),
            (None, None, Some(home)) => PathBuf::from(home).join(".cache/glxy-e2e"),
            (None, None, None) => bail!("set GLXY_E2E_CACHE to a directory for MockServer"),
        };
        let bundle = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(mockserver::install(&cache))
            .context("installing MockServer")?;
        let logs = tempfile::Builder::new().prefix("glxy-e2e-run-").tempdir()?;
        // Started on the main thread, which outlives every test.
        let server = MockServer::start(&bundle, logs.path())?;
        Ok(Self { bin, server, logs })
    }

    fn run(&self, test: &Test) -> Result<(), Failed> {
        let ctx = Ctx {
            name: test.name.clone(),
            bin: self.bin.clone(),
            mock: self
                .server
                .scoped(&format!("/{}", test.name.replace("::", "/"))),
        };
        // One runtime per test: its processes die with this thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime
            .block_on((test.run)(ctx))
            .map_err(|err| format!("{err:?}").into())
    }
}

fn main() -> ExitCode {
    let args = Arguments::from_args();
    let tests = scenarios::all();
    let suite = if args.list {
        None
    } else {
        match Suite::start() {
            Ok(suite) => Some(Arc::new(suite)),
            Err(err) => {
                eprintln!("error: {err:?}");
                return ExitCode::FAILURE;
            }
        }
    };

    let trials = tests
        .into_iter()
        .map(|test| {
            let suite = suite.clone();
            let ignored = test.ignored;
            Trial::test(test.name.clone(), move || match &suite {
                Some(suite) => suite.run(&test),
                None => Err("the suite was not started".into()),
            })
            .with_ignored_flag(ignored)
        })
        .collect();
    let conclusion = libtest_mimic::run(&args, trials);

    if let Some(mut suite) = suite.and_then(Arc::into_inner)
        && conclusion.has_failed()
    {
        suite.logs.disable_cleanup(true);
        eprintln!(
            "MockServer log: {}",
            suite.logs.path().join("mockserver.log").display()
        );
    }
    conclusion.exit_code()
}
