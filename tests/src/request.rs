//! Requests the session server sent to the model, normalized across providers.

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use mockserver_client::Body;
use mockserver_client::HttpRequest;
use serde_json::Value;

use crate::llm::Provider;

/// One completion request as the provider sent it.
#[derive(Debug)]
pub struct ModelRequest {
    pub provider: Provider,
    pub body: Value,
}

impl ModelRequest {
    pub fn parse(provider: Provider, request: &HttpRequest) -> Result<Self> {
        let body = match &request.body {
            Some(Body::Typed { json, .. }) => serde_json::from_str(json)?,
            Some(Body::Plain(text)) => serde_json::from_str(text)?,
            Some(Body::Object(map)) => map
                .get("json")
                .cloned()
                .unwrap_or(Value::Object(map.clone())),
            other => bail!("unexpected request body: {other:?}"),
        };
        Ok(Self { provider, body })
    }

    /// The model named in the body. Gemini names it in the URL path instead.
    pub fn model(&self) -> Result<String> {
        match self.provider {
            Provider::OpenAi | Provider::Anthropic | Provider::Ollama => self.body["model"]
                .as_str()
                .map(str::to_string)
                .context("the request names no model"),
            Provider::Google => bail!("Gemini requests name the model in the URL path"),
        }
    }

    /// Names of the tools offered to the model, sorted.
    pub fn tool_names(&self) -> Vec<String> {
        let names: Vec<&Value> = match self.provider {
            Provider::OpenAi | Provider::Ollama => self
                .items("tools")
                .map(|t| &t["function"]["name"])
                .collect(),
            Provider::Anthropic => self.items("tools").map(|t| &t["name"]).collect(),
            Provider::Google => self
                .items("tools")
                .flat_map(|t| t["functionDeclarations"].as_array().into_iter().flatten())
                .map(|f| &f["name"])
                .collect(),
        };
        let mut names: Vec<String> = names
            .into_iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        names.sort();
        names
    }

    /// Text of the last user message.
    pub fn last_user_text(&self) -> Result<String> {
        let message = match self.provider {
            Provider::OpenAi | Provider::Ollama | Provider::Anthropic => self
                .items("messages")
                .filter(|m| m["role"] == "user")
                .filter(|m| !self.is_tool_result_message(m))
                .last(),
            Provider::Google => self
                .items("contents")
                .filter(|m| m["role"] == "user")
                .last(),
        };
        let message = message.context("no user message")?;
        Ok(texts(message).join("\n"))
    }

    /// Text of the assistant's earlier replies, oldest first.
    pub fn assistant_texts(&self) -> Vec<String> {
        let (key, role) = match self.provider {
            Provider::OpenAi | Provider::Ollama | Provider::Anthropic => ("messages", "assistant"),
            Provider::Google => ("contents", "model"),
        };
        self.items(key)
            .filter(|m| m["role"] == role)
            .map(|m| texts(m).join(""))
            .filter(|text| !text.is_empty())
            .collect()
    }

    /// Outputs of tool calls sent back to the model, oldest first.
    pub fn tool_results(&self) -> Vec<String> {
        match self.provider {
            Provider::OpenAi | Provider::Ollama => self
                .items("messages")
                .filter(|m| m["role"] == "tool")
                .map(|m| texts(m).join("\n"))
                .collect(),
            Provider::Anthropic => self
                .items("messages")
                .flat_map(|m| m["content"].as_array().into_iter().flatten())
                .filter(|block| block["type"] == "tool_result")
                .map(|block| texts(block).join("\n"))
                .collect(),
            Provider::Google => self
                .items("contents")
                .flat_map(|m| m["parts"].as_array().into_iter().flatten())
                .filter_map(|part| part.get("functionResponse"))
                .map(|response| texts(&response["response"]).join("\n"))
                .collect(),
        }
    }

    fn is_tool_result_message(&self, message: &Value) -> bool {
        message["content"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "tool_result"))
    }

    fn items(&self, key: &str) -> impl Iterator<Item = &Value> {
        self.body[key].as_array().into_iter().flatten()
    }
}

/// Every text fragment of a message, content block or part list.
fn texts(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(items) => items.iter().flat_map(texts).collect(),
        Value::Object(map) => ["content", "text", "parts"]
            .iter()
            .filter_map(|key| map.get(*key))
            .flat_map(texts)
            .collect(),
        _ => Vec::new(),
    }
}
