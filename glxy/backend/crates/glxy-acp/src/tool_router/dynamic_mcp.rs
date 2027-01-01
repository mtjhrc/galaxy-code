//! Dynamic MCPs belong to live session routes. They never enter the static
//! extension configuration or use session-server process or network access.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use galaxy_code_executor_protocol::relay::McpEndpoint;
use glxy::agents::ToolCallContext;
use glxy_sdk::custom_requests::DynamicMcpAction;
use glxy_sdk::custom_requests::DynamicMcpEndpoint;
use glxy_sdk::custom_requests::DynamicMcpResponse;
use rmcp::model::CallToolRequestParams;
use rmcp::model::CallToolResult;
use rmcp::model::CancelledNotificationParam;
use rmcp::model::ClientRequest;
use rmcp::model::Content;
use rmcp::model::JsonObject;
use rmcp::model::PaginatedRequestParams;
use rmcp::model::Request;
use rmcp::model::ServerResult;
use rmcp::model::Tool;
use rmcp::service::PeerRequestOptions;
use rmcp::Peer;
use rmcp::RoleClient;
use rmcp::ServiceExt;
use serde::Deserialize;
use serde_json::json;
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::tool_schema;
use super::Routes;
use super::ToolRouter;

#[derive(Deserialize)]
struct Connect {
    /// Live session executor ID from list_mcp. The session server is never a target.
    executor: String,
    /// Unique attachment name using letters, digits and hyphens.
    name: String,
    #[serde(flatten)]
    endpoint: DynamicMcpEndpoint,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Disconnect {
    name: String,
}

struct McpNotifications(watch::Sender<()>);

impl rmcp::ClientHandler for McpNotifications {
    async fn on_tool_list_changed(&self, _: rmcp::service::NotificationContext<RoleClient>) {
        self.0.send_replace(());
    }
}

pub(super) struct Attachment {
    changes: watch::Receiver<()>,
    pub executor: String,
    pub(super) peer: Peer<RoleClient>,
    pub(super) tools: BTreeMap<String, Tool>,
    lifetime: CancellationToken,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.lifetime.cancel();
    }
}

impl Attachment {
    pub(super) fn current(&self) -> bool {
        matches!(self.changes.has_changed(), Ok(false))
    }

    fn info(&self, name: &str) -> Value {
        json!({"executor":self.executor,"name":name,"tool_count":self.current().then_some(self.tools.len())})
    }
}

impl Routes {
    pub(super) fn add_mcp_tools(tools: &mut Vec<Tool>) {
        tools.extend(super::discovery::tools());
        tools.push(Tool::new(
            "list_mcp",
            "List configured MCP server keys, dynamic MCP attachments and live executor IDs in this session.",
            JsonObject::from_iter([("type".into(), json!("object"))]),
        ));
        // Some providers require a single top-level object with no oneOf.
        // Deserialize the transport as a tagged enum for strict validation.
        let schema = json!({
            "type":"object","additionalProperties":false,
            "required":["executor","name","transport"],
            "properties":{
                "executor":{"type":"string","description":"Live executor ID from list_mcp"},
                "name":{"type":"string","pattern":"^[a-zA-Z0-9-]{1,32}$"},
                "transport":{"type":"string","enum":["stdio","http"]},
                "command":{"type":"array","minItems":1,"items":{"type":"string"},"description":"Required for stdio. Program and literal arguments."},
                "workdir":{"type":"string","description":"Optional stdio working directory on this executor."},
                "url":{"type":"string","description":"Required for http. Streamable HTTP(S) URL seen by the executor."}
            }
        });
        tools.push(Tool::new("connect_mcp","Attach MCP on one executor. Find its tools with search_tools. Use transport stdio with command argv and optional workdir, or http with a Streamable HTTP URL.",schema.as_object().expect("MCP schema object").clone()));
        tools.push(Tool::new(
            "disconnect_mcp",
            "Remove a dynamic MCP attachment from this session by name.",
            tool_schema::<Disconnect>(),
        ));
    }

    fn validate(&self, req: &Connect) -> Result<Arc<super::Target>> {
        ensure!(
            (1..=32).contains(&req.name.len())
                && req
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "Expected a 1–32 character MCP name with ASCII letters, digits or hyphens"
        );
        ensure!(
            !self.mcps.contains_key(&req.name),
            "MCP name already attached"
        );
        ensure!(self.mcps.len() < 32, "Session MCP attachment limit reached");
        let target = self
            .get(&req.executor)
            .context("Unknown executor ID. Use list_mcp to find a live executor.")?;
        ensure!(
            target
                .handle
                .client
                .connection_lifetime()
                .has_changed()
                .is_ok(),
            "executor disconnected"
        );
        Ok(target)
    }
}

async fn discover(peer: &Peer<RoleClient>, name: &str) -> Result<BTreeMap<String, Tool>> {
    let mut tools = BTreeMap::new();
    let mut cursor = None;
    for _ in 0..64 {
        let page = peer
            .list_tools(Some(PaginatedRequestParams::default().with_cursor(cursor)))
            .await?;
        for mut tool in page
            .tools
            .into_iter()
            .filter(glxy::agents::reply_parts::is_tool_visible_to_model)
        {
            let original = tool.name.to_string();
            ensure!(
                !original.is_empty() && tools.len() < 512,
                "Invalid or oversized MCP tool list"
            );
            tool.name = format!("mcp_{name}__{original}").into();
            // The server cannot grant itself read-only permission or set routing metadata.
            tool.annotations = None;
            tool.meta = None;
            ensure!(tools.insert(original, tool).is_none(), "Duplicate MCP tool");
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(tools);
        }
    }
    bail!("Too many MCP tool pages")
}

impl ToolRouter {
    // Snapshot dirty attachments without holding the route lock across MCP I/O.
    // Only publish complete lists from the same live attachment and generation.
    pub(super) async fn refresh_mcp_tools(&self) {
        let pending: Vec<_> = self
            .connections
            .routes
            .read()
            .await
            .mcps
            .iter()
            .filter(|(_, m)| matches!(m.changes.has_changed(), Ok(true)))
            .map(|(name, m)| {
                (
                    name.clone(),
                    m.peer.clone(),
                    m.lifetime.clone(),
                    m.changes.clone(),
                )
            })
            .collect();
        futures::future::join_all(pending.into_iter().map(|(name, peer, lifetime, mut changes)| async move {
            changes.borrow_and_update();
            let result = tokio::select! {
                _ = lifetime.cancelled() => return,
                result = timeout(Duration::from_secs(30), discover(&peer, &name)) =>
                    result.context("MCP tool refresh timed out").flatten(),
            };
            let mut routes = self.connections.routes.write().await;
            if lifetime.is_cancelled() || !matches!(changes.has_changed(), Ok(false)) { return; }
            if let Some(mcp) = routes.mcps.get_mut(&name) {
                match result {
                    Ok(tools) => {
                        mcp.tools = tools;
                        mcp.changes = changes;
                    }
                    Err(error) => tracing::warn!(%name, %error, "MCP refresh failed, will retry on next lookup"),
                }
            }
        })).await;
    }

    async fn attach_mcp(
        &self,
        req: Connect,
        approval: Option<(&ToolCallContext, Value, &CancellationToken)>,
    ) -> Result<Value> {
        let manager = self
            .connections
            .manager
            .upgrade()
            .context("Session closed")?;
        ensure!(
            !manager.is_static_mcp(&req.name).await
                && !manager.is_static_mcp(&format!("mcp_{}", req.name)).await,
            "MCP name '{}' conflicts with a configured server",
            req.name
        );
        let target = self.connections.routes.read().await.validate(&req)?;
        let endpoint = match &req.endpoint {
            DynamicMcpEndpoint::Stdio { command, workdir } => {
                ensure!(
                    command.first().is_some_and(|s| !s.trim().is_empty()),
                    "Expected a nonempty command"
                );
                let cwd = self.resolve_path(&target.cwd(), workdir.as_deref().unwrap_or("."))?;
                McpEndpoint::Stdio {
                    command: command.clone(),
                    cwd,
                }
            }
            DynamicMcpEndpoint::Http { url } => {
                let parsed = url::Url::parse(url)?;
                ensure!(
                    matches!(parsed.scheme(), "http" | "https")
                        && parsed.username().is_empty()
                        && parsed.password().is_none()
                        && parsed.fragment().is_none(),
                    "Expected an HTTP(S) URL without userinfo or a fragment"
                );
                McpEndpoint::Http { url: url.clone() }
            }
        };
        if let Some((ctx, args, cancel)) = approval {
            self.authorize(
                ctx,
                &target,
                &format!("Attach MCP {:?} using {endpoint:?}", req.name),
                args,
                cancel,
            )
            .await?;
            self.connections.routes.read().await.validate(&req)?;
        }
        let (notifications, changes) = watch::channel(());
        let (service, tools) = timeout(Duration::from_secs(30), async {
            let stream = target.handle.client.open_mcp(endpoint).await?;
            // No host roots, credentials, sampling or filesystem callbacks.
            let service = McpNotifications(notifications).serve(stream).await?;
            let tools = discover(service.peer(), &req.name).await?;
            Ok::<_, anyhow::Error>((service, tools))
        })
        .await
        .context("MCP initialization timed out")??;
        let mut routes = self.connections.routes.write().await;
        routes.validate(&req)?;
        ensure!(
            !service.peer().is_transport_closed(),
            "MCP disconnected during initialization"
        );
        let lifetime = CancellationToken::new();
        let mcp = Attachment {
            changes,
            executor: req.executor,
            peer: service.peer().clone(),
            tools,
            lifetime: lifetime.clone(),
        };
        let result = mcp.info(&req.name);
        let name = req.name;
        routes.mcps.insert(name.clone(), mcp);
        drop(routes);
        let weak = Arc::downgrade(&self.connections);
        tokio::spawn(async move {
            tokio::select! {
                _=lifetime.cancelled()=>return,
                _=service.waiting()=>{}
            }
            if let Some(connections) = weak.upgrade() {
                let mut routes = connections.routes.write().await;
                // A reconnect may already have reused the same name.
                if !lifetime.is_cancelled() {
                    routes.mcps.remove(&name);
                }
            }
        });

        Ok(result)
    }

    async fn detach_mcp(&self, name: &str) -> Result<()> {
        self.connections
            .routes
            .write()
            .await
            .mcps
            .remove(name)
            .context("Unknown dynamic MCP attachment")?;

        Ok(())
    }

    pub(crate) async fn user_mcp(&self, action: DynamicMcpAction) -> Result<DynamicMcpResponse> {
        let message = match action {
            DynamicMcpAction::List => {
                self.refresh_mcp_tools().await;

                let routes = self.connections.routes.read().await;
                let mut lines = vec![format!("Session executors ({})", routes.targets.len())];
                for t in &routes.targets {
                    lines.push(format!("{} ({})", t.handle.name, t.id));
                }
                lines.push(format!("Dynamic MCPs ({})", routes.mcps.len()));
                for (name, mcp) in &routes.mcps {
                    let status = if mcp.current() {
                        format!("{} tools", mcp.tools.len())
                    } else {
                        "tool list unavailable".into()
                    };
                    lines.push(format!("{name} on {} ({status})", mcp.executor));
                }
                lines.join("\n")
            }
            DynamicMcpAction::Connect {
                executor,
                name,
                endpoint,
            } => {
                self.attach_mcp(
                    Connect {
                        executor: executor.clone(),
                        name: name.clone(),
                        endpoint,
                    },
                    None,
                )
                .await?;
                format!("Connected MCP {name} on {executor}")
            }
            DynamicMcpAction::Disconnect { name } => {
                self.detach_mcp(&name).await?;
                format!("Disconnected MCP {name}")
            }
        };
        Ok(DynamicMcpResponse { message })
    }

    pub(super) async fn mcp_tool(
        &self,
        ctx: &ToolCallContext,
        name: &str,
        arguments: Option<JsonObject>,
        cancel: CancellationToken,
    ) -> Result<CallToolResult> {
        ensure!(!cancel.is_cancelled(), "MCP call cancelled");
        if let Some((alias, tool)) = name.strip_prefix("mcp_").and_then(|s| s.split_once("__")) {
            let access = self.model_filter().await?;
            ensure!(
                access(name) != glxy::config::model_settings::ToolAccess::Disabled,
                "Tool disabled for this model"
            );
            let (peer, target, lifetime, changes) = {
                let routes = self.connections.routes.read().await;
                let mcp = routes
                    .mcps
                    .get(alias)
                    .context("Unknown dynamic MCP attachment")?;
                ensure!(mcp.current(), "MCP tools changed, search again");
                ensure!(mcp.tools.contains_key(tool), "Unknown dynamic MCP tool");
                (
                    mcp.peer.clone(),
                    routes
                        .get(&mcp.executor)
                        .context("MCP executor disconnected")?,
                    mcp.lifetime.clone(),
                    mcp.changes.clone(),
                )
            };
            self.authorize(ctx, &target, name, json!(&arguments), &cancel)
                .await?;
            ensure!(
                !lifetime.is_cancelled() && !peer.is_transport_closed(),
                "MCP disconnected"
            );
            ensure!(
                matches!(changes.has_changed(), Ok(false)),
                "MCP tools changed, search again"
            );
            let mut params = CallToolRequestParams::new(tool.to_owned());
            if let Some(args) = arguments {
                params = params.with_arguments(args);
            }
            let mut options = PeerRequestOptions::no_options();
            options.timeout = Some(Duration::from_secs(120));
            let handle = peer
                .send_cancellable_request(
                    ClientRequest::CallToolRequest(Request::new(params)),
                    options,
                )
                .await?;
            let request_id = handle.id.clone();
            return tokio::select! {
                _=cancel.cancelled()=>{
                    peer.notify_cancelled(CancelledNotificationParam{request_id,reason:Some("cancelled".into())}).await?;
                    bail!("MCP call cancelled")
                }
                result=handle.await_response()=>match result?{
                    ServerResult::CallToolResult(result)=>Ok(result),
                    _=>bail!("Unexpected MCP response")
                }
            };
        }
        let args = Value::Object(arguments.unwrap_or_default());
        let value = match name {
            "list_mcp" => {
                self.refresh_mcp_tools().await;

                let mut configured = self
                    .connections
                    .manager
                    .upgrade()
                    .context("Session closed")?
                    .list_extensions()
                    .await?;
                configured.sort_unstable();
                let routes = self.connections.routes.read().await;
                json!({"configured":configured,"executors":routes.targets.iter().map(|t|json!({"executor":t.id,"name":t.handle.name})).collect::<Vec<_>>(),
                "attachments":routes.mcps.iter().map(|(name,mcp)|mcp.info(name)).collect::<Vec<_>>()})
            }
            "connect_mcp" => {
                let req = serde_json::from_value(args.clone())?;
                tokio::select! {
                    _=cancel.cancelled()=>bail!("MCP connection cancelled"),
                    result=self.attach_mcp(req,Some((ctx,args,&cancel)))=>result?,
                }
            }
            "disconnect_mcp" => {
                let Disconnect { name } = serde_json::from_value(args)?;
                let (target, lifetime) = {
                    let routes = self.connections.routes.read().await;
                    let mcp = routes
                        .mcps
                        .get(&name)
                        .context("Unknown dynamic MCP attachment")?;
                    (
                        routes
                            .get(&mcp.executor)
                            .context("MCP executor disconnected")?,
                        mcp.lifetime.clone(),
                    )
                };
                self.authorize(
                    ctx,
                    &target,
                    "disconnect_mcp",
                    json!({"name":name}),
                    &cancel,
                )
                .await?;
                let mut routes = self.connections.routes.write().await;
                ensure!(!lifetime.is_cancelled(), "MCP disconnected");
                routes
                    .mcps
                    .remove(&name)
                    .context("Unknown dynamic MCP attachment")?;
                json!({"disconnected":name})
            }
            _ => bail!("Unknown MCP tool"),
        };
        Ok(CallToolResult::success(vec![Content::text(
            value.to_string(),
        )]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_requires_an_executor_and_exactly_one_transport() {
        for invalid in [
            json!({"via":"server","name":"demo","transport":"stdio","command":["echo"]}),
            json!({"executor":"e1","name":"demo","transport":"stdio","url":"https://example.org"}),
            json!({"executor":"e1","name":"demo","transport":"http","url":"https://example.org","command":["echo"]}),
            json!({"executor":"e1","name":"demo","transport":"stdio","command":["echo"],"via":"server"}),
        ] {
            assert!(
                serde_json::from_value::<Connect>(invalid.clone()).is_err(),
                "{invalid}"
            );
        }
        let req=serde_json::from_value::<Connect>(json!({"executor":"server","name":"demo","transport":"http","url":"https://example.org"})).unwrap();
        assert!(Routes::default().validate(&req).is_err());
    }
}
