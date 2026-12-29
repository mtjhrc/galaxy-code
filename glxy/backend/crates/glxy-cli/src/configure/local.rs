//! Discover OpenAI-compatible servers on the session host. Ports are hints, not identity.
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use futures::future::join_all;
use glxy::config::Config;
use reqwest::Client;
use reqwest::StatusCode;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Endpoint {
    port: u16,
    prefix: &'static str,
    hint: &'static str,
}

const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        port: 11434,
        prefix: "v1",
        hint: "Ollama",
    },
    Endpoint {
        port: 13305,
        prefix: "api/v1",
        hint: "Lemonade",
    },
    Endpoint {
        port: 8000,
        prefix: "v1",
        hint: "oMLX / vLLM",
    },
    Endpoint {
        port: 8080,
        prefix: "v1",
        hint: "Gufo / llama.cpp",
    },
    Endpoint {
        port: 1234,
        prefix: "v1",
        hint: "LM Studio",
    },
];

impl Endpoint {
    fn url(self) -> String {
        format!("http://127.0.0.1:{}/{}", self.port, self.prefix)
    }

    async fn probe(self, client: &Client, key: Option<&str>) -> Result<Catalog> {
        let mut request = client.get(format!("{}/models", self.url()));
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        let mut response = request.send().await?;
        if key.is_none()
            && matches!(
                response.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            )
        {
            return Ok(Catalog::Locked);
        }
        ensure!(
            response.status().is_success(),
            "Model listing returned {}",
            response.status()
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= 4 * 1024 * 1024,
                "Model listing exceeds 4 MiB"
            );
            bytes.extend_from_slice(&chunk);
        }
        let json: Value = serde_json::from_slice(&bytes)?;
        let rows = json["data"]
            .as_array()
            .context("Expected a model list in data")?;
        let mut models = Vec::new();
        for row in rows {
            let id = row["id"].as_str().context("Model missing a string ID")?;
            ensure!(
                !id.trim().is_empty() && !id.contains(char::is_control),
                "Invalid model ID"
            );
            models.push(id.to_owned());
        }
        models.sort();
        models.dedup();
        Ok(Catalog::Models(models))
    }

    fn save(self, config: &Config, model: &str, reference: Option<String>) -> Result<()> {
        let id = format!("local_{}_{}", self.port, self.prefix.replace('/', "_"));
        let url = format!("{}/chat/completions", self.url());
        let key = format!("{id}_api_key");
        config.edit(|values| {
            let providers = values
                .entry("providers")
                .or_insert_with(|| toml::Value::Table(Default::default()))
                .as_table_mut()
                .context("providers must be a table")?;
            if let Some(existing) = providers.get(&id) {
                ensure!(
                    existing.get("base_url").and_then(toml::Value::as_str) == Some(&url)
                        && existing.get("engine").and_then(toml::Value::as_str) == Some("openai")
                        && existing.get("base_path").is_none(),
                    "Provider {id} already points to another API. Edit it in the backend config."
                );
                if reference.is_some() {
                    providers[&id]
                        .as_table_mut()
                        .context("Expected a provider table")?
                        .insert("requires_auth".into(), true.into());
                }
            } else {
                let mut fields = toml::Table::new();
                fields.insert("engine".into(), "openai".into());
                fields.insert(
                    "display_name".into(),
                    format!("Local · {}", self.port).into(),
                );
                fields.insert("base_url".into(), url.into());
                fields.insert("requires_auth".into(), reference.is_some().into());
                fields.insert("supports_streaming".into(), true.into());
                fields.insert("dynamic_models".into(), true.into());
                fields.insert("skip_canonical_filtering".into(), true.into());
                fields.insert("models".into(), toml::Value::Array(Vec::new()));
                providers.insert(id.clone(), fields.into());
            }
            if let Some(reference) = reference {
                values.insert(key, reference.into());
            }
            values.insert("provider".into(), id.into());
            values.insert("model".into(), model.into());
            Ok(())
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Catalog {
    Locked,
    Models(Vec<String>),
}

#[derive(Clone, PartialEq, Eq)]
enum Choice {
    Server(usize),
    Manual,
    Rescan,
    Back,
}

fn discovery_client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()?)
}

pub(super) async fn discover(config: &Config) -> Result<bool> {
    let client = discovery_client()?;
    loop {
        let spin = cliclack::spinner();
        spin.start("Checking local model servers on 127.0.0.1");
        let results = join_all(
            ENDPOINTS
                .iter()
                .map(|endpoint| endpoint.probe(&client, None)),
        )
        .await;
        spin.stop("Local scan complete. Engine names are port hints.");
        let mut choices = cliclack::select("Choose a local API");
        if !results.iter().any(Result::is_ok) {
            cliclack::log::info("No local model servers found. Start one or enter its port.")?;
        }
        for (index, (endpoint, result)) in ENDPOINTS.iter().zip(&results).enumerate() {
            let status = match result {
                Ok(Catalog::Models(models)) => format!("{} models", models.len()),
                Ok(Catalog::Locked) => "API key required".to_owned(),
                Err(error) => {
                    if !error
                        .downcast_ref::<reqwest::Error>()
                        .is_some_and(reqwest::Error::is_connect)
                    {
                        cliclack::log::warning(format!("{}   {error}", endpoint.url()))?;
                    }
                    continue;
                }
            };
            choices = choices.item(
                Choice::Server(index),
                endpoint.url(),
                format!("{} · {status}", endpoint.hint),
            );
        }
        let choice = choices
            .item(
                Choice::Manual,
                "Enter a local port",
                "Custom port or API key",
            )
            .item(
                Choice::Rescan,
                "Scan again",
                "Start a server or install a model first",
            )
            .item(Choice::Back, "Back", "")
            .interact()?;
        let (endpoint, catalog) = match choice {
            Choice::Back => return Ok(false),
            Choice::Rescan => continue,
            Choice::Manual => {
                let port: String = cliclack::input("Port on 127.0.0.1")
                    .validate(|s: &String| {
                        if s.parse::<u16>().is_ok_and(|p| p > 0) {
                            Ok(())
                        } else {
                            Err("Use a port from 1 to 65535")
                        }
                    })
                    .interact()?;
                let prefix = cliclack::select("API path")
                    .item("v1", "/v1", "")
                    .item("api/v1", "/api/v1", "")
                    .interact()?;
                let endpoint = Endpoint {
                    port: port.parse()?,
                    prefix,
                    hint: "Local",
                };
                let catalog = if cliclack::confirm("Use an API key?")
                    .initial_value(false)
                    .interact()?
                {
                    Catalog::Locked
                } else {
                    endpoint.probe(&client, None).await?
                };
                (endpoint, catalog)
            }
            Choice::Server(index) => (
                ENDPOINTS[index],
                results
                    .into_iter()
                    .nth(index)
                    .context("Missing selected endpoint")??,
            ),
        };
        let (models, reference) = match catalog {
            Catalog::Models(models) => (models, None),
            Catalog::Locked => {
                cliclack::log::info(format!(
                    "The selected key will be sent to {}",
                    endpoint.url()
                ))?;
                let name = super::api_variable()?;
                let key = std::env::var(&name)?;
                let Catalog::Models(models) = endpoint.probe(&client, Some(&key)).await? else {
                    anyhow::bail!("Server refused authentication")
                };
                (models, Some(format!("env({name})")))
            }
        };
        let mut select = cliclack::select("Choose a chat model");
        for (index, model) in models.iter().enumerate() {
            select = select.item(Some(index), model, "");
        }
        let Some(index) = select
            .item(
                Some(models.len()),
                "Enter a model ID manually",
                "For models missing from the list",
            )
            .item(None, "Back", "")
            .filter_mode()
            .interact()?
        else {
            continue;
        };
        let model = match models.get(index) {
            Some(id) => id.clone(),
            None => cliclack::input("Exact model ID")
                .validate(|id: &String| {
                    if id.trim().is_empty() || id.contains(char::is_control) {
                        Err("Enter a model ID")
                    } else {
                        Ok(())
                    }
                })
                .interact::<String>()?,
        };
        if cliclack::confirm(format!(
            "Use {model} at {} as the backend default?",
            endpoint.url()
        ))
        .interact()?
        {
            endpoint.save(config, &model, reference)?;
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glxy::config::declarative_providers::load_custom_providers;
    use pretty_assertions::assert_eq;
    use std::io::BufRead;
    use std::io::BufReader;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn local_api_addresses() {
        let urls = ENDPOINTS
            .iter()
            .map(|endpoint| format!("{}   {}/models", endpoint.hint, endpoint.url()))
            .collect::<Vec<_>>()
            .join("\n");
        insta::assert_snapshot!(urls);
    }

    async fn probe(status: &str, body: &str, key: Option<&str>) -> Result<Catalog> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = Endpoint {
            port: listener.local_addr()?.port(),
            prefix: "api/v1",
            hint: "Test",
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let server = std::thread::spawn(move || -> std::io::Result<_> {
            let (mut stream, _) = listener.accept()?;
            let request = BufReader::new(&stream)
                .lines()
                .take_while(|line| line.as_ref().is_ok_and(|s| !s.is_empty()))
                .collect::<std::io::Result<Vec<_>>>()?;
            stream.write_all(reply.as_bytes())?;
            Ok(request)
        });
        let result = endpoint.probe(&discovery_client()?, key).await;
        let request = server.join().unwrap()?;
        assert_eq!(request[0], "GET /api/v1/models HTTP/1.1");
        assert_eq!(
            request
                .iter()
                .find(|line| line.starts_with("authorization: "))
                .cloned(),
            key.map(|k| format!("authorization: Bearer {k}"))
        );
        result
    }

    #[tokio::test]
    async fn listing_preserves_ids_and_handles_locked_and_empty_servers() -> Result<()> {
        assert_eq!(probe("401 Unauthorized", "", None).await?, Catalog::Locked);
        assert_eq!(
            probe("200 OK", r#"{"data":[]}"#, None).await?,
            Catalog::Models(vec![])
        );
        assert_eq!(
            probe(
                "200 OK",
                r#"{"data":[{"id":"z"},{"id":"A/x:1"},{"id":"z"}]}"#,
                Some("test-key")
            )
            .await?,
            Catalog::Models(vec!["A/x:1".into(), "z".into()])
        );
        for body in ["{}", r#"{"data":[{}]}"#, r#"{"data":[{"id":"\u001b[1m"}]}"#] {
            assert!(probe("200 OK", body, None).await.is_err());
        }
        Ok(())
    }

    #[test]
    fn rerun_preserves_other_settings_and_refuses_endpoint_collision() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("backend.toml");
        let config = Config::new(&path, "test")?;
        config.set_param("max_turns", 12)?;
        let endpoint = ENDPOINTS[1];
        endpoint.save(&config, "first", None)?;
        endpoint.save(&config, "second", Some("env(LOCAL_KEY)".into()))?;
        let providers = load_custom_providers(&config)?;
        assert_eq!(providers.len(), 1);
        let provider = &providers[0];
        assert_eq!(
            (
                &provider.name,
                provider.base_url.as_str(),
                provider.requires_auth
            ),
            (
                &config.get_provider()?,
                "http://127.0.0.1:13305/api/v1/chat/completions",
                true
            )
        );
        assert_eq!(config.get_model()?, "second");
        assert_eq!(
            config.get_param::<String>(&provider.api_key_env)?,
            "env(LOCAL_KEY)"
        );
        assert_eq!(config.get_param::<u32>("max_turns")?, 12);
        config.edit(|values| {
            values["providers"][&provider.name]["base_url"] = "http://example.invalid".into();
            Ok(())
        })?;
        let before = std::fs::read(&path)?;
        assert!(endpoint.save(&config, "third", None).is_err());
        assert_eq!(std::fs::read(&path)?, before);
        Ok(())
    }
}
