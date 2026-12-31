//! Test registry. Every scenario is an async function taking a [`Ctx`] and
//! the provider it runs against.

mod chat;
mod images;
mod models;
mod monty;
mod team;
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
}

pub fn all() -> Vec<Test> {
    let all = &Provider::ALL;
    let one = &[Provider::OpenAi];
    let mut tests = Registry::default();
    tests.add("chat::replies", all, chat::replies);
    tests.add("images::roundtrip", all, images::roundtrip);
    tests.add("chat::remembers_history", all, chat::remembers_history);
    tests.add(
        "chat::recovers_from_provider_errors",
        one,
        chat::recovers_from_provider_errors,
    );
    // Gemini names the model in the URL path, which the mock routes by.
    let model_in_body = &[Provider::OpenAi, Provider::Anthropic, Provider::Ollama];
    tests.add(
        "models::titles_use_session_model",
        model_in_body,
        models::titles_use_session_model,
    );
    tests.add(
        "models::titles_use_configured_fast_model",
        model_in_body,
        models::titles_use_configured_fast_model,
    );
    tests.add("monty::compose", all, monty::compose);
    tests.add("team::switch", one, team::switch);
    tests.add("monty::cancel", one, monty::cancel);
    tests.add("monty::coroutine", all, monty::coroutine);
    tests.add("monty::deferred", one, monty::deferred);
    tests.add("monty::dynamic", one, monty::dynamic);
    tests.add("monty::disabled", one, monty::disabled);
    tests.add("monty::denied", one, monty::denied);
    tests.add("monty::declined", one, monty::declined);
    tests.add("tools::runs_shell", all, tools::runs_shell);
    tests.add("tools::writes_file", all, tools::writes_file);
    tests.add("tools::declines_shell", one, tools::declines_shell);
    tests.add("tools::disconnect", one, tools::disconnect);
    tests.add("tools::connect_policy", one, tools::connect_policy);
    tests.add("tools::ssh", one, tools::ssh);
    tests.add("tools::managed", one, tools::managed);
    tests.add("tools::handoff", one, tools::handoff);
    tests.add("tools::transfer", one, tools::transfer);
    tests.add("tools::pipe", one, tools::pipe);
    tests.add("tools::deny_transfer", one, tools::deny_transfer);
    tests.add("tools::failed_transfer", one, tools::failed_transfer);
    tests.add(
        "tools::shell_runs_in_workspace",
        one,
        tools::shell_runs_in_workspace,
    );
    tests.add("tools::shell_workdir", one, tools::shell_workdir);
    tests.add("tools::tool_selection", all, tools::tool_selection);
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
        for &provider in providers {
            self.0.push(Test {
                name: format!("{name}::{provider}"),
                run: Arc::new(move |ctx| Box::pin(scenario(ctx, provider))),
            });
        }
    }
}
