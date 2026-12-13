//! Providers under test and scripted model conversations.

use std::fmt;

use mockserver_client::llm;
use serde_json::Value;
use serde_json::json;

/// The model id every test session uses. It only has to be consistent
/// between the session server and the mock expectations.
pub const MODEL: &str = "e2e-mock-model";

/// Prompts of the session server's own model calls, which run alongside the
/// conversation, and the fixed replies the mock gives them.
const BACKGROUND: &[(&str, &str)] = &[
    ("Generate a short title", TITLE),
    ("Summarize this tool call", TOOL_SUMMARY),
];

/// The session title the mock model generates.
pub const TITLE: &str = "E2E Session Title";

/// The summary the mock model gives every tool call.
pub const TOOL_SUMMARY: &str = "running the e2e tool call";

/// A real provider implementation in the session server, pointed at MockServer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    OpenAi,
    Anthropic,
    Google,
    Ollama,
}

impl Provider {
    pub const ALL: [Provider; 4] = [
        Provider::OpenAi,
        Provider::Anthropic,
        Provider::Google,
        Provider::Ollama,
    ];

    /// The session server's provider id.
    pub fn id(self) -> &'static str {
        match self {
            Provider::OpenAi => "openai",
            Provider::Anthropic => "anthropic",
            Provider::Google => "google",
            Provider::Ollama => "ollama",
        }
    }

    /// The wire format MockServer must speak. Ollama uses the OpenAI-compatible API.
    fn wire(self) -> &'static str {
        match self {
            Provider::OpenAi | Provider::Ollama => llm::Provider::OPENAI,
            Provider::Anthropic => llm::Provider::ANTHROPIC,
            Provider::Google => llm::Provider::GEMINI,
        }
    }

    /// The completion endpoint, relative to the provider host.
    pub fn completion_path(self) -> String {
        match self {
            Provider::OpenAi | Provider::Ollama => "v1/chat/completions".to_string(),
            Provider::Anthropic => "v1/messages".to_string(),
            Provider::Google => format!("v1beta/models/{MODEL}:streamGenerateContent"),
        }
    }

    /// The model-list endpoint and a response that offers only [`MODEL`].
    pub fn models(self) -> (&'static str, Value) {
        match self {
            Provider::OpenAi => (
                "v1/models",
                json!({ "object": "list", "data": [{ "id": MODEL, "object": "model" }] }),
            ),
            Provider::Anthropic => (
                "v1/models",
                json!({ "data": [{ "id": MODEL, "type": "model" }], "has_more": false }),
            ),
            Provider::Google => (
                "v1beta/models",
                json!({ "models": [{ "name": format!("models/{MODEL}") }] }),
            ),
            Provider::Ollama => ("api/tags", json!({ "models": [{ "name": MODEL }] })),
        }
    }

    /// Session server environment selecting this provider at `host` with a
    /// fake credential.
    pub fn env(self, host: &str) -> Vec<(&'static str, String)> {
        let fake_key = "e2e-fake-key".to_string();
        let mut env = vec![
            ("GLXY_PROVIDER", self.id().to_string()),
            ("GLXY_MODEL", MODEL.to_string()),
        ];
        match self {
            Provider::OpenAi => env.extend([
                ("OPENAI_HOST", host.to_string()),
                ("OPENAI_API_KEY", fake_key),
            ]),
            Provider::Anthropic => env.extend([
                ("ANTHROPIC_HOST", host.to_string()),
                ("ANTHROPIC_API_KEY", fake_key),
            ]),
            Provider::Google => env.extend([
                ("GOOGLE_HOST", host.to_string()),
                ("GOOGLE_API_KEY", fake_key),
            ]),
            Provider::Ollama => env.push(("OLLAMA_HOST", host.to_string())),
        }
        env
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// Answers the session server's background requests ahead of any [`Script`].
pub fn background_expectations(provider: Provider, path: &str) -> Vec<Value> {
    BACKGROUND
        .iter()
        .map(|(prompt, reply)| {
            let mut expectation = llm::llm_mock(path)
                .with_provider(provider.wire())
                .with_model(MODEL)
                .responding_with(llm::completion().with_text(*reply).streaming())
                .build();
            expectation["httpRequest"]["body"] =
                json!({ "type": "STRING", "string": prompt, "subString": true });
            expectation["priority"] = json!(100);
            expectation
        })
        .collect()
}

/// Whether `body` is one of the session server's background requests.
pub fn is_background(body: &str) -> bool {
    BACKGROUND.iter().any(|(prompt, _)| body.contains(prompt))
}

/// What the mocked model answers with.
#[derive(Clone, Debug)]
pub enum Reply {
    Text(String),
    ToolCall { name: String, arguments: Value },
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Self {
        Reply::Text(text.into())
    }

    pub fn tool_call(name: impl Into<String>, arguments: Value) -> Self {
        Reply::ToolCall {
            name: name.into(),
            arguments,
        }
    }

    /// Every provider in the session server requests a streamed response.
    fn completion(&self, turn: usize) -> llm::Completion {
        let completion = match self {
            Reply::Text(text) => llm::completion().with_text(text),
            Reply::ToolCall { name, arguments } => llm::completion().with_tool_call(
                llm::tool_use(name)
                    .with_id(format!("call_e2e_{turn}"))
                    .with_arguments(arguments.to_string()),
            ),
        };
        completion.streaming()
    }
}

/// An ordered model conversation. Each request must match the next turn's
/// condition, so an unexpected request fails instead of getting a reply.
#[derive(Clone, Debug, Default)]
pub struct Script {
    turns: Vec<(When, Reply)>,
}

#[derive(Clone, Debug)]
enum When {
    UserSaid(String),
    ToolResult,
}

impl Script {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answer when the latest user message contains `text`.
    pub fn on_user(mut self, text: impl Into<String>, reply: Reply) -> Self {
        self.turns.push((When::UserSaid(text.into()), reply));
        self
    }

    /// Answer when the latest message is a tool result. Matching by tool name
    /// is left out because providers identify results differently.
    pub fn on_tool_result(mut self, reply: Reply) -> Self {
        self.turns.push((When::ToolResult, reply));
        self
    }

    /// MockServer expectations for this script at `path`.
    pub fn expectations(&self, provider: Provider, path: &str) -> Vec<Value> {
        let mut conversation = llm::conversation()
            .with_path(path)
            .with_provider(provider.wire())
            .with_model(MODEL);
        for (index, (when, reply)) in self.turns.iter().enumerate() {
            let turn = match when {
                When::UserSaid(text) => llm::turn().when_latest_message_contains(text),
                When::ToolResult => llm::turn().when_latest_message_role(llm::Role::TOOL),
            };
            conversation = conversation.turn(turn.responding_with(reply.completion(index)));
        }
        conversation.build()
    }
}
