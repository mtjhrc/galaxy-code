use super::*;
use crate::common_tests::fixtures::PermissionDecision;
use glxy::conversation::message::Message;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolRequestParams;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;

struct Monitor {
    model: ModelConfig,
    reports: mpsc::UnboundedSender<Value>,
}

#[async_trait::async_trait]
impl Provider for Monitor {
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
        _system: &str,
        messages: &[Message],
        tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        let code = |id: &str, args: Value| {
            Message::assistant().with_tool_request(
                id.to_owned(),
                Ok(CallToolRequestParams::new("code")
                    .with_arguments(args.as_object().unwrap().clone())),
            )
        };
        let last = messages.last().unwrap();
        let text = last.as_concat_text();
        let response = if tools.is_empty() {
            Message::assistant().with_text("summary")
        } else if text == "start and cancel" {
            code(
                "start-sleep",
                json!({"code":"import asyncio\nawait asyncio.sleep(30)","background":true}),
            )
        } else if text == "fail" {
            code(
                "fail",
                json!({"code":"raise ValueError('monitor failed')","background":true}),
            )
        } else if text == "monitor" {
            code(
                "start",
                json!({"code":r#"import asyncio
yield_to_model("started")
await asyncio.sleep(0.1)
inventory = await call("list_executors")
yield_to_model({"executors":inventory})
answer = await yield_to_model("retry?")
await asyncio.sleep(0.01)
answer["value"] + 1"#}),
            )
        } else {
            let value: Value =
                if let Some(output) = last.content.iter().find_map(|c| c.as_tool_response_text()) {
                    if output == "Cancelled background script" {
                        json!(output)
                    } else {
                        serde_json::from_str(&output)
                            .unwrap_or_else(|_| panic!("code failed: {output}"))
                    }
                } else {
                    assert!(text.starts_with("[Background code task "), "{text}");
                    serde_json::from_str(text.split_once('\n').unwrap().1).unwrap()
                };
            self.reports.send(value.clone()).unwrap();
            if last
                .content
                .iter()
                .any(|c| c.as_tool_response().is_some_and(|r| r.id == "start-sleep"))
            {
                code("cancel", json!({"cancel":value["task"]}))
            } else if value["status"] == "yielded" {
                code(
                    "resume",
                    json!({"resume":value["resume"],"value":{"value":41},"background":true}),
                )
            } else {
                Message::assistant().with_text("ack")
            }
        };
        Ok(Box::pin(futures::stream::iter([Ok((
            Some(response),
            None,
        ))])))
    }
}

#[test]
fn code_notification_sleep_and_resume_wake_an_idle_agent() {
    run_test(async {
        let (reports, mut rx) = mpsc::unbounded_channel();
        let factory: AcpProviderFactory = Arc::new(move |_, model, _| {
            let reports = reports.clone();
            Box::pin(async move { Ok(Arc::new(Monitor { model, reports }) as Arc<dyn Provider>) })
        });
        let config = TestConnectionConfig {
            provider_factory: Some(factory),
            ..Default::default()
        };
        let openai = OpenAiFixture::new(vec![], Arc::new(EnforceSessionId::default())).await;
        let mut conn = AcpServerConnection::new(config, openai).await;
        let SessionData { mut session, .. } = conn.new_session().await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            session
                .prompt("start and cancel", PermissionDecision::AllowOnce)
                .await
                .unwrap();
            assert!(rx.recv().await.unwrap()["task"].is_string());
            assert_eq!(
                rx.recv().await.unwrap(),
                json!("Cancelled background script")
            );
            session
                .prompt("fail", PermissionDecision::AllowOnce)
                .await
                .unwrap();
            assert!(rx.recv().await.unwrap()["task"].is_string());
            let failure = rx.recv().await.unwrap();
            assert_eq!(failure["status"], "failed");
            assert!(failure["error"]
                .as_str()
                .unwrap()
                .contains("monitor failed"));
            session
                .prompt("monitor", PermissionDecision::AllowOnce)
                .await
                .unwrap();
            let start = rx.recv().await.unwrap();
            assert!(start["task"].is_string());
            assert_eq!(start["data"], "started");
            assert_eq!(
                rx.recv().await.unwrap(),
                json!({"status":"running","data":{"executors":[]},"output":""})
            );
            let question = rx.recv().await.unwrap();
            assert_eq!(question["data"], "retry?");
            assert!(question["resume"].is_string());
            let resumed = rx.recv().await.unwrap();
            assert_eq!(resumed["status"], "running");
            assert_eq!(
                rx.recv().await.unwrap(),
                json!({"status":"completed","output":"42"})
            );
        })
        .await
        .unwrap();
    });
}
