use super::parse_args;
use super::tool_schema;
use super::ToolRouter;
use crate::server::broker::Broker;
use anyhow::Context;
use anyhow::Result;
use rmcp::model::JsonObject;
use rmcp::model::Tool;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use serde_json::Value;
use std::sync::Arc;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Spawn {
    title: String,
    instructions: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SendMessage {
    recipient: String,
    message: String,
    #[serde(default)]
    mode: glxy_sdk::custom_requests::MessageMode,
}

pub(super) fn tools() -> [Tool; 3] {
    [
 Tool::new("spawn_agent","Start an independent teammate with the same model and shared executor permissions. Returns its ID immediately. Ask it to send_message with results.",tool_schema::<Spawn>()),
 Tool::new("list_peers","List live agents in this team with IDs, parents and activity, including yourself.",JsonObject::from_iter([("type".into(),json!("object"))])),
 Tool::new("send_message","Queue a message to any other agent in this team by ID, including Main. Wakes an idle recipient. No automatic reply.",tool_schema::<SendMessage>()),
 ]
}

impl ToolRouter {
    pub(crate) fn join_team(
        &mut self,
        broker: Arc<Broker>,
        root: Option<Arc<Self>>,
        activity: Option<Arc<crate::server::activity::Activity>>,
    ) {
        self.activity = activity;
        if let Some(root) = root {
            let agent = self.agent.clone();
            let connections = Arc::get_mut(&mut self.connections).expect("unpublished router");
            connections.routes = root.connections.routes.clone();
            connections.observers = root.connections.observers.clone();
            let mut observers = connections.observers.lock().unwrap();
            observers.retain(|agent| agent.strong_count() > 0);
            observers.push(agent);
        }
        self.broker = Some(broker);
    }
    pub(super) async fn team_call(&self, name: &str, args: Option<JsonObject>) -> Result<Value> {
        let team = self.broker.as_ref().context("team unavailable")?;
        let caller = self.session_id.0.as_ref();
        match name {
            "spawn_agent" => {
                let Spawn {
                    title,
                    instructions,
                } = parse_args(args).map_err(anyhow::Error::msg)?;
                Ok(json!({"id":team.spawn(caller,&title,&instructions).await?}))
            }
            "send_message" => {
                let SendMessage {
                    recipient,
                    message,
                    mode,
                } = parse_args(args).map_err(anyhow::Error::msg)?;
                Ok(json!({"queued":team.send(caller,&recipient,&message,mode).await?}))
            }
            "list_peers" => team.peers(caller).await,
            _ => anyhow::bail!("unknown team operation"),
        }
    }
}
