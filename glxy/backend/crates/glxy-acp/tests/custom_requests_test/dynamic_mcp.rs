use super::*;
use crate::common_tests::fixtures::PermissionDecision;
use glxy::conversation::message::Message;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolRequestParams;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;

const ECHO: &str = "mcp_demo__echo";
const COMMAND: [&str; 2] = ["python3", "echo_mcp.py"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrappers {
    Default,
    Direct,
}

struct McpProvider {
    wrappers: Wrappers,
    model: ModelConfig,
    connect: Arc<std::sync::OnceLock<Value>>,
    prompt_cache: std::sync::OnceLock<Value>,
}

#[async_trait::async_trait]
impl Provider for McpProvider {
    fn get_name(&self) -> &str {
        "openai"
    }

    fn get_model_config(&self) -> ModelConfig {
        self.model.clone()
    }

    async fn fetch_recommended_models(&self) -> Result<Vec<String>, ProviderError> {
        Ok(vec![self.model.model_name.clone()])
    }

    async fn stream(
        &self,
        _model: &ModelConfig,
        _session: &str,
        system: &str,
        messages: &[Message],
        tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        // Auxiliary inferences, e.g. session title generation, have no tools.
        if tools.is_empty() {
            return Ok(Box::pin(futures::stream::iter([Ok((
                Some(Message::assistant().with_text("Echo session")),
                None,
            ))])));
        }
        let replies: Vec<_> = messages
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|c| c.as_tool_response_text())
            .collect();
        let executor = |i: usize| {
            let result: Value = serde_json::from_str(&replies[i]).expect("connect_executor result");
            result["executor"].as_str().unwrap().to_owned()
        };
        let available = |name: &str| tools.iter().any(|t| t.name == name);
        let call = |name: &str, args: Value| {
            assert!(available(name), "missing {name} after {replies:?}");
            Message::assistant().with_tool_request(
                format!("step{}", replies.len()),
                Ok(CallToolRequestParams::new(name.to_string())
                    .with_arguments(args.as_object().unwrap().clone())),
            )
        };

        let direct_wrappers = self.wrappers == Wrappers::Direct;
        assert_eq!(
            [available("search_tools"), available("call_tool")],
            [direct_wrappers; 2]
        );
        let wrapper = |name: &str, args: Value| {
            if direct_wrappers {
                return call(name, args);
            }
            let code = format!("import json\nresult = await call({name:?}, {args})\nprint(json.dumps(result) if isinstance(result, dict) else result)");
            call("code", json!({"code":code}))
        };
        assert!(!available(ECHO));
        assert!(!available("connect_mcp") && !available("disconnect_mcp"));
        let direct = if replies.len() < 18 {
            "direct__echo"
        } else {
            "direct__repeat"
        };
        assert_eq!(
            tools
                .iter()
                .filter(|t| t.name.starts_with("direct__"))
                .map(|t| t.name.as_ref())
                .collect::<Vec<_>>(),
            [direct]
        );
        assert!(!tools.iter().any(|t| t.name == "lazy__echo"));
        assert!(system.contains("Echo instructions direct"), "{system}");
        assert!(!system.contains("Echo instructions lazy"));
        assert!(!system.contains("Echo instructions dynamic"));
        for request in messages
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|c| c.as_tool_request())
        {
            let name = &request.tool_call.as_ref().unwrap().name;
            assert!(
                matches!(
                    name.as_ref(),
                    "direct__echo"
                        | "code"
                        | "connect_executor"
                        | "search_tools"
                        | "call_tool"
                        | "list_mcp"
                        | "disconnect_executor"
                ),
                "Unexpected call in history: {name}"
            );
        }
        // Only the direct MCP schema change at step 18 should alter the prefix.
        if replies.len() < 18 {
            let prompt_cache = json!([system, tools]);
            assert_eq!(
                self.prompt_cache.get_or_init(|| prompt_cache.clone()),
                &prompt_cache
            );
        }
        let echo = |name: &str| {
            wrapper(
                "call_tool",
                json!({"name":name,"arguments":{"text":"from a model"}}),
            )
        };
        let dynamic = ECHO;
        let message = match replies.len() {
            0 => call("connect_executor", self.connect.get().unwrap().clone()),
            1 | 13 => {
                let code = format!(
                    r#"import json
machine = await get_executor("guest")
demo = await machine.attach_mcp("demo", {COMMAND:?})
print(json.dumps(demo.info))"#
                );
                call("code", json!({"code":code}))
            }
            2 => {
                assert!(replies[1].contains("tool_count"), "{replies:?}");
                wrapper("search_tools", json!({"query":"ECHO"}))
            }
            3 => {
                let found: Value = serde_json::from_str(&replies[2]).unwrap();
                let tools = found["tools"].as_array().unwrap();
                assert_eq!(tools.len(), 2);
                let entries: Vec<_> = tools
                    .iter()
                    .map(|entry| {
                        assert_eq!(entry["inputSchema"]["required"], json!(["text"]));
                        (
                            entry["name"].as_str().unwrap(),
                            entry["instructions"].as_str().unwrap(),
                        )
                    })
                    .collect();
                assert_eq!(
                    entries,
                    [
                        ("lazy__echo", "Echo instructions lazy"),
                        (dynamic, "Echo instructions dynamic"),
                    ]
                );
                call(
                    "code",
                    json!({"code": "demo = await get_mcp('demo')\nprint(await demo.echo(text='from a model'))"}),
                )
            }
            4 => {
                assert_eq!(replies[3], "echo: from a model\n");
                echo("lazy__echo")
            }
            5 => {
                assert_eq!(replies[4].trim_end(), "echo: from a model");
                call("list_mcp", json!({}))
            }
            6 => {
                let attached: Value = serde_json::from_str(&replies[1]).unwrap();
                let inventory: Value = serde_json::from_str(&replies[5]).unwrap();
                assert_eq!(
                    inventory,
                    json!({
                        "executors":[{"executor":self.connect.get().unwrap()["via"],"name":"host"},{"executor":executor(0), "name":"guest"}],
                        "configured":["direct","lazy"],
                        "attachments":[attached],
                    })
                );
                wrapper("search_tools", json!({"query":""}))
            }
            7 => {
                let found: Value = serde_json::from_str(&replies[6]).unwrap();
                let names: Vec<_> = found["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| t["name"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    names,
                    ["lazy__repeat", "lazy__restricted", "mcp_demo__repeat"]
                );
                call(
                    "code",
                    json!({"code": "demo = await get_mcp('demo')\nprint(await demo.repeat(text='from a model'))"}),
                )
            }
            8 => {
                assert_eq!(replies[7], "echo: from a model\n");
                call(
                    "code",
                    json!({"code":"lazy = await get_mcp('lazy')\nprint(await lazy.repeat(text='from a model'))"}),
                )
            }
            9 => {
                assert_eq!(replies[8].trim_end(), "echo: from a model");
                echo(dynamic)
            }
            10 => {
                assert!(replies[9].contains("unavailable"), "{replies:?}");
                call(
                    "code",
                    json!({"code":"demo = await get_mcp('demo')\nawait demo.detach()"}),
                )
            }
            11 => echo(dynamic),
            12 => {
                assert!(replies[11].contains("unavailable"), "{replies:?}");
                echo("direct__echo")
            }
            14 => {
                assert!(replies[12].contains("unavailable"));
                call("disconnect_executor", json!({"executor":executor(0)}))
            }
            15 => call("connect_executor", self.connect.get().unwrap().clone()),
            16 => echo("lazy__restricted"),
            17 => {
                assert!(replies[16].contains("declined"), "{replies:?}");
                assert_ne!(executor(0), executor(15));
                Message::assistant().with_tool_request(
                    "direct-change",
                    Ok(CallToolRequestParams::new("direct__echo")
                        .with_arguments(json!({"text":"direct"}).as_object().unwrap().clone())),
                )
            }
            18 => {
                assert_eq!(replies[17], "echo: direct");
                call(
                    "code",
                    json!({"code":"direct = await get_mcp('direct')\nprint(await direct.repeat(text='configured'))"}),
                )
            }
            19 => {
                assert_eq!(replies[18], "echo: configured\n");
                Message::assistant().with_text(executor(15))
            }
            _ => panic!("unexpected replies: {replies:?}"),
        };
        Ok(Box::pin(futures::stream::iter([Ok((Some(message), None))])))
    }
}

#[test]
fn dynamic_mcp_model_and_acp_lifecycle() {
    check_lifecycle(Wrappers::Default);
}

#[test]
fn dynamic_mcp_with_direct_wrappers() {
    check_lifecycle(Wrappers::Direct);
}

fn check_lifecycle(wrappers: Wrappers) {
    run_test(async move {
        let overrides = match wrappers {
            Wrappers::Default => "",
            Wrappers::Direct => "search_tools = true\ncall_tool = true",
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Only the executor's working directory contains the relative script.
        std::fs::write(
            root.join(COMMAND[1]),
            include_str!("../test_data/echo_mcp.py"),
        )
        .unwrap();
        let socket = root.join("executor.sock");
        let uri = format!("unix://{}", socket.display());
        let host_uri = uri.clone();
        let guest = Arc::new(std::sync::OnceLock::new());
        let connect = guest.clone();
        let server =
            tokio::spawn(async move { galaxy_code_executor::run_main_with_listen_url(&uri).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !socket.exists() {
                assert!(!server.is_finished());
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let factory: AcpProviderFactory = Arc::new(move |_, model, _| {
            let connect = connect.clone();
            Box::pin(async move {
                Ok(Arc::new(McpProvider {
                    wrappers,
                    model,
                    connect,
                    prompt_cache: Default::default(),
                }) as Arc<dyn Provider>)
            })
        });
        let script = root.join(COMMAND[1]);
        std::fs::write(
            root.join(glxy::config::base::BACKEND_CONFIG_FILE),
            format!(
                r#"
provider = "openai"
model = "{model}"
[tools]
{overrides}
list_mcp = true
disconnect_executor = true
[permissions.user]
never_allow = ["lazy__restricted"]
[extensions.direct]
type = "stdio"
name = "direct"
enabled = true
cmd = "python3"
args = ["{script}", "direct"]
[extensions.lazy]
type = "stdio"
name = "lazy"
enabled = true
discovery = "deferred"
cmd = "python3"
args = ["{script}", "lazy"]
"#,
                model = glxy_test_support::TEST_MODEL,
                script = script.display()
            ),
        )
        .unwrap();
        let config = TestConnectionConfig {
            data_root: root.to_owned(),
            provider_factory: Some(factory),
            ..Default::default()
        };
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(config, openai).await;
        let SessionData { mut session, .. } = conn.new_session().await.unwrap();
        let host = attach_host(&conn, &session.session_id().0, &host_uri, root).await;
        guest
            .set(json!({"name":"guest","uri":host_uri,"root":root,"via":host}))
            .unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(40),
            session.prompt("Exercise the echo tool", PermissionDecision::AllowOnce),
        )
        .await
        .unwrap()
        .unwrap();

        // Opening another thread on the same connection unloads the first.
        let other_openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut other_conn =
            AcpServerConnection::new(TestConnectionConfig::default(), other_openai).await;
        let other = other_conn.new_session().await.unwrap().session;
        let id = session.session_id().0.clone();
        let mcp = |action: Value| {
            send_custom(
                conn.cx(),
                "_glxy/mcp",
                json!({"sessionId":id, "action":action}),
            )
        };
        let tools = || send_custom(conn.cx(), "_glxy/tools", json!({"sessionId":id}));
        let attach = |executor: &str| {
            json!({
                "op":"connect", "name":"demo", "executor":executor,
                "endpoint":{"transport":"stdio", "command":COMMAND}
            })
        };
        let list = || mcp(json!({"op":"list"}));
        let before = list().await.unwrap();
        let message = before["message"].as_str().unwrap();
        assert!(
            message.contains(&format!("guest ({})", result.text)),
            "{before}"
        );
        assert!(!message.contains("demo"), "{before}");
        assert!(mcp(attach("server")).await.is_err());
        assert!(!tools().await.unwrap().to_string().contains(ECHO));

        for name in ["direct", "lazy"] {
            let mut conflict = attach(&result.text);
            conflict["name"] = json!(name);
            let error = mcp(conflict).await.unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("conflicts with a configured server"),
                "{error}"
            );
        }
        mcp(attach(&result.text)).await.unwrap();
        let connected = list().await.unwrap();
        assert!(
            connected["message"].as_str().unwrap().contains("demo"),
            "{connected}"
        );
        assert!(!tools().await.unwrap().to_string().contains(ECHO));
        let other_tools = send_custom(
            other_conn.cx(),
            "_glxy/tools",
            json!({
                "sessionId":other.session_id().0,
            }),
        )
        .await
        .unwrap();
        assert!(!other_tools.to_string().contains(ECHO));
        let foreign = send_custom(
            other_conn.cx(),
            "_glxy/mcp",
            json!({
                "sessionId":other.session_id().0, "action":attach(&result.text)
            }),
        )
        .await;
        assert!(foreign.is_err(), "{foreign:?}");
        mcp(json!({"op":"disconnect", "name":"demo"}))
            .await
            .unwrap();
        assert_eq!(list().await.unwrap(), before);
        assert!(!tools().await.unwrap().to_string().contains(ECHO));
        server.abort();
    });
}
