//! Test registry. Every scenario is an async function taking a [`Ctx`] and
//! the provider it runs against.

mod chat;
mod tools;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Result;

use crate::galaxy::Ctx;
use crate::llm::Provider;

type Run = Arc<dyn Fn(Ctx) -> Pin<Box<dyn Future<Output = Result<()>>>> + Send + Sync>;

pub struct Test {
    pub name: String,
    pub run: Run,
    /// Known failures, run only with `--ignored`.
    pub ignored: bool,
}

pub fn all() -> Vec<Test> {
    let all = &Provider::ALL;
    let one = &[Provider::OpenAi];
    let mut tests = Registry::default();
    tests.add("chat::replies", all, chat::replies);
    tests.add("chat::remembers_history", all, chat::remembers_history);
    tests.add(
        "chat::recovers_from_provider_errors",
        one,
        chat::recovers_from_provider_errors,
    );
    tests.add("tools::runs_shell", all, tools::runs_shell);
    tests.add("tools::writes_file", all, tools::writes_file);
    tests.add("tools::declines_shell", one, tools::declines_shell);
    tests.known_bug(
        "tools::shell_runs_in_workspace",
        one,
        tools::shell_runs_in_workspace,
    );
    tests.0
}

#[derive(Default)]
struct Registry(Vec<Test>);

impl Registry {
    /// Registers `scenario` once per provider, named `{name}::{provider}`.
    fn add<F, Fut>(&mut self, name: &str, providers: &[Provider], scenario: F)
    where
        F: Fn(Ctx, Provider) -> Fut + Copy + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + 'static,
    {
        self.register(name, providers, scenario, false);
    }

    /// Like [`Registry::add`] for a scenario that fails until a bug is fixed.
    fn known_bug<F, Fut>(&mut self, name: &str, providers: &[Provider], scenario: F)
    where
        F: Fn(Ctx, Provider) -> Fut + Copy + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + 'static,
    {
        self.register(name, providers, scenario, true);
    }

    fn register<F, Fut>(&mut self, name: &str, providers: &[Provider], scenario: F, ignored: bool)
    where
        F: Fn(Ctx, Provider) -> Fut + Copy + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + 'static,
    {
        for &provider in providers {
            self.0.push(Test {
                name: format!("{name}::{provider}"),
                run: Arc::new(move |ctx| Box::pin(scenario(ctx, provider))),
                ignored,
            });
        }
    }
}
