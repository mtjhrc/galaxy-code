//! Session-private executor routes. A route is always inserted after its
//! parent, so a single forward pass finds every dependent connection.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Weak;
use std::time::Duration;

use agent_client_protocol::v1::schema::PermissionOption;
use agent_client_protocol::v1::schema::PermissionOptionKind;
use agent_client_protocol::v1::schema::RequestPermissionOutcome;
use agent_client_protocol::v1::schema::RequestPermissionRequest;
use agent_client_protocol::v1::schema::ToolCallId;
use agent_client_protocol::v1::schema::ToolCallUpdate;
use agent_client_protocol::v1::schema::ToolCallUpdateFields;
use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::UnixExecServerConnectArgs;
use galaxy_code_executor_protocol::ReadProjectHintsParams;
use glxy::agents::Agent;
use glxy::agents::ExtensionManager;
use glxy::agents::ToolCallContext;
use glxy_sdk::custom_requests::ExecutorPermission;
use glxy_sdk::custom_requests::CONNECT_ALLOW;
use glxy_sdk::custom_requests::CONNECT_ASK;
use rmcp::model::JsonObject;
use rmcp::model::Tool;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use serde_json::Value;
use tokio::sync::RwLock;
use tokio::time::timeout;

use super::fs_router::FsRouter;
use super::registry::ExecutorHandle;
use super::tool_schema;
use super::ToolRouter;

const SERVER: &str = "server";

const MAX_TARGETS: usize = 64;
const MAX_HOPS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Connect {
    /// Live executor ID from list_executors that will open the socket.
    via: String,
    /// Unique display label for the child.
    name: String,
    /// Absolute unix:///path on the selected dialer.
    uri: String,
    /// Absolute starting directory on the child.
    root: PathBuf,
}

impl Connect {
    fn socket_args(&self) -> Result<UnixExecServerConnectArgs> {
        ensure!(!self.name.trim().is_empty(), "empty executor name");
        ensure!(
            self.root.is_absolute(),
            "expected an absolute root directory"
        );
        let args = super::config::unix_args(&self.uri)?;
        let path = &args.socket_path;
        ensure!(
            path.is_absolute()
                && !path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir),
            "expected absolute socket path without .."
        );
        Ok(args)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Disconnect {
    executor: String,
}

pub(super) struct Target {
    pub id: String,
    pub handle: ExecutorHandle,
    pub root: PathBuf,
    pub(super) cwd: std::sync::RwLock<PathBuf>,
    pub jobs: super::jobs::Jobs,
    pub file_lock: tokio::sync::Mutex<()>,
    pub via: String,
    pub permission: std::sync::RwLock<glxy_sdk::custom_requests::ExecutorPermission>,
    model_attached: bool,
}

impl Target {
    fn info(&self) -> Value {
        json!({"executor":self.id,"name":self.handle.name,"via":self.via,"root":self.root,"cwd":self.cwd(),"detachable":self.model_attached,"permission":*self.permission.read().unwrap(),"processes":self.jobs.inventory()})
    }
}

#[derive(Default)]
pub(super) struct Routes {
    pub mcps: std::collections::BTreeMap<String, super::dynamic_mcp::Attachment>,
    pub targets: Vec<Arc<Target>>,
}

impl Routes {
    pub fn tools(&self) -> Vec<Tool> {
        let mut tools = vec![Tool::new(
            "list_executors",
            "List executor IDs, routes, roots and current directories for this session.",
            JsonObject::from_iter([("type".into(), json!("object"))]),
        )];
        if !self.targets.is_empty() {
            tools.push(Tool::new(
                "connect_executor",
                "Attach a child through a Unix socket on a live executor. Use a known socket path and the parent ID from list_executors.",
                tool_schema::<Connect>(),
            ));
        }
        if self.targets.iter().any(|target| target.model_attached) {
            tools.push(Tool::new(
                "disconnect_executor",
                "Detach a session-owned executor and all descendants. Does not destroy the environment.",
                tool_schema::<Disconnect>(),
            ));
        }
        if !self.targets.is_empty() {
            tools.extend(super::catalog::build_tools(self));
        }
        if self.targets.len() >= 2 {
            tools.push(super::transfer::tool());
        }
        self.add_mcp_tools(&mut tools);
        tools
    }

    pub fn get(&self, id: &str) -> Option<Arc<Target>> {
        self.targets.iter().find(|t| t.id == id).cloned()
    }

    pub fn inventory(&self) -> Value {
        Value::Array(self.targets.iter().map(|t| t.info()).collect())
    }

    fn validate_attachment(&self, name: &str) -> Result<()> {
        ensure!(
            self.targets.len() < MAX_TARGETS,
            "session executor limit reached"
        );
        ensure!(
            !self.targets.iter().any(|t| t.handle.name == name),
            "executor name already in use"
        );
        Ok(())
    }

    fn parent(&self, req: &Connect) -> Result<Arc<Target>> {
        self.validate_attachment(&req.name)?;
        let parent = self
            .get(&req.via)
            .ok_or_else(|| anyhow::anyhow!("unknown executor route {}", req.via))?;
        let mut current = parent.clone();
        for _ in 0..MAX_HOPS {
            ensure!(
                current
                    .handle
                    .client
                    .connection_lifetime()
                    .has_changed()
                    .is_ok(),
                "executor disconnected"
            );
            if current.via == SERVER {
                return Ok(parent);
            }
            current = self
                .get(&current.via)
                .ok_or_else(|| anyhow::anyhow!("parent disconnected"))?;
        }
        bail!("executor route depth limit reached")
    }

    fn remove(&mut self, id: &str) -> Vec<String> {
        let mut removed = Vec::new();
        self.targets.retain(|t| {
            if t.id == id || removed.contains(&t.via) {
                removed.push(t.id.clone());
                t.handle.client.close();
                false
            } else {
                true
            }
        });
        self.mcps.retain(|_, mcp| !removed.contains(&mcp.executor));
        removed
    }
}

pub(super) struct Connections {
    pub routes: Arc<RwLock<Routes>>,
    pub observers: Arc<std::sync::Mutex<Vec<Weak<Agent>>>>,
    pub manager: Weak<ExtensionManager>,
    pub shutdown: tokio_util::sync::CancellationToken,
}

impl Drop for Connections {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

impl Drop for Routes {
    fn drop(&mut self) {
        for target in &self.targets {
            target.handle.client.close();
        }
    }
}

enum Attachment {
    User(FsRouter),
    Managed(ExecServerClient),
    Model(ExecutorPermission),
}

impl Connections {
    pub fn watch(self: &Arc<Self>, target: &Target) {
        let mut lifetime = target.handle.client.connection_lifetime();
        let id = target.id.clone();
        let weak = Arc::downgrade(self);
        let shutdown = self.shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = lifetime.changed() => {},
                _ = shutdown.cancelled() => return,
            }
            if let Some(connections) = weak.upgrade() {
                let removed = connections.routes.write().await.remove(&id);
                if !removed.is_empty() {
                    connections.refresh().await;
                }
            }
        });
    }

    pub(super) async fn refresh(&self) {
        let observers = self.observers.lock().unwrap().clone();
        for agent in observers.into_iter().filter_map(|agent| agent.upgrade()) {
            agent
                .extension_manager
                .invalidate_tools_cache_and_bump_version()
                .await;
        }
    }

    #[cfg(test)]
    async fn attach(self: &Arc<Self>, req: Connect) -> Result<Value> {
        self.attach_from(req, Attachment::Model(ExecutorPermission::Ask))
            .await
    }

    async fn attach_from(self: &Arc<Self>, req: Connect, source: Attachment) -> Result<Value> {
        let root = super::to_absolute(&req.root).map_err(anyhow::Error::msg)?;
        let client = match &source {
            Attachment::Managed(client) => client.clone(),
            Attachment::User(_) => {
                self.routes.read().await.validate_attachment(&req.name)?;
                ExecServerClient::connect_unix(req.socket_args()?).await?
            }
            Attachment::Model(_) => {
                let parent = self.routes.read().await.parent(&req)?;
                parent.handle.client.connect_via(req.socket_args()?).await?
            }
        };
        let hints = timeout(
            TIMEOUT,
            client.fs_read_project_hints(ReadProjectHintsParams {
                root: root.to_path_buf(),
            }),
        )
        .await??
        .content;
        let mut routes = self.routes.write().await;
        if !matches!(source, Attachment::Model(_)) {
            routes.validate_attachment(&req.name)?;
        } else {
            routes.parent(&req)?;
        }
        let target = Arc::new(Target {
            id: uuid::Uuid::now_v7().to_string(),
            jobs: super::jobs::Jobs::new(self.manager.clone()),
            file_lock: Default::default(),
            via: req.via,
            cwd: std::sync::RwLock::new(req.root.clone()),
            root: req.root,
            model_attached: matches!(source, Attachment::Model(_)),
            permission: std::sync::RwLock::new(match &source {
                Attachment::Model(permission) => *permission,
                Attachment::User(_) | Attachment::Managed(_) => ExecutorPermission::Ask,
            }),
            handle: ExecutorHandle {
                name: req.name,
                uri: req.uri,
                client,
                fs_router: match source {
                    Attachment::Model(_) | Attachment::Managed(_) => FsRouter::executor_only(),
                    Attachment::User(router) => router,
                },
            },
        });
        let result = target.info();
        self.watch(&target);
        routes.targets.push(target.clone());
        drop(routes);
        // Injection must precede the refresh so the next inference includes the hints.
        if let Some(content) = hints {
            let observers = self.observers.lock().unwrap().clone();
            let executor_id = &target.id;
            let key = format!("executor_hints:{executor_id}");
            let root = target.root.display();
            let instruction = format!("### Project Hints ({root})\n{content}");
            for agent in observers.into_iter().filter_map(|agent| agent.upgrade()) {
                agent
                    .extend_system_prompt(key.clone(), instruction.clone())
                    .await;
            }
        }
        self.refresh().await;
        Ok(result)
    }
}

impl ToolRouter {
    pub(crate) async fn user_start(
        &self,
        req: &glxy_sdk::custom_requests::ExecutorStartRequest,
    ) -> Result<String> {
        ensure!(!req.name.trim().is_empty(), "empty executor name");
        self.connections
            .routes
            .read()
            .await
            .validate_attachment(&req.name)?;
        let (client, root, uri) = super::managed::start(req, &self.cx).await?;
        let target = Connect {
            via: SERVER.into(),
            name: req.name.clone(),
            uri: uri.clone(),
            root,
        };
        self.connections
            .attach_from(target, Attachment::Managed(client))
            .await?;
        Ok(uri)
    }

    pub(crate) async fn user_connect(
        &self,
        req: &glxy_sdk::custom_requests::ExecutorConnectRequest,
    ) -> Result<()> {
        let mounts = req
            .mounts
            .iter()
            .map(|spec| {
                super::fs_router::parse_mount(spec)
                    .with_context(|| format!("Invalid mount {spec:?}, expected absolute paths"))
            })
            .collect::<Result<Vec<_>>>()?;
        let router = FsRouter {
            acp: self.acp_backend.clone(),
            mounts,
        };
        self.connections
            .attach_from(
                Connect {
                    via: SERVER.into(),
                    name: req.name.clone(),
                    uri: req.uri.clone(),
                    root: req.root.clone().unwrap_or_else(|| self.root.clone()),
                },
                Attachment::User(router),
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn user_disconnect(&self, name: &str) -> Result<()> {
        let mut routes = self.connections.routes.write().await;
        let id = routes
            .targets
            .iter()
            .find(|t| t.handle.name == name)
            .with_context(|| format!("No executor named {name:?}"))?
            .id
            .clone();
        routes.remove(&id);
        drop(routes);
        self.connections.refresh().await;
        Ok(())
    }

    pub(crate) async fn user_executors(&self) -> Vec<glxy_sdk::custom_requests::ExecutorInfo> {
        self.connections
            .routes
            .read()
            .await
            .targets
            .iter()
            .map(|t| glxy_sdk::custom_requests::ExecutorInfo {
                cwd: t.cwd(),
                executor: t.id.clone(),
                name: t.handle.name.clone(),
                uri: t.handle.uri.clone(),
                via: t.via.clone(),
            })
            .collect()
    }

    pub(super) async fn request_approval(
        &self,
        ctx: &ToolCallContext,
        title: String,
        args: Value,
    ) -> Result<()> {
        let options = vec![
            PermissionOption::new("allow_once", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new("reject_once", "Deny", PermissionOptionKind::RejectOnce),
        ];
        ensure!(
            self.select_approval(ctx, title, args, options).await? == "allow_once",
            "Operation denied"
        );
        Ok(())
    }

    async fn select_approval(
        &self,
        ctx: &ToolCallContext,
        title: String,
        args: Value,
        options: Vec<PermissionOption>,
    ) -> Result<String> {
        let id = ctx
            .tool_call_request_id
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Operation requires an interactive approval"))?;
        let update = ToolCallUpdate::new(
            ToolCallId::new(id),
            ToolCallUpdateFields::new().title(title).raw_input(args),
        );
        let _approval = self
            .activity
            .as_ref()
            .map(crate::server::activity::Activity::approval)
            .transpose()?;
        let response = self
            .cx
            .connection()?
            .send_request(RequestPermissionRequest::new(
                self.session_id.clone(),
                update,
                options,
            ))
            .block_task()
            .await?;
        let RequestPermissionOutcome::Selected(choice) = response.outcome else {
            bail!("Operation cancelled");
        };
        Ok(choice.option_id.0.to_string())
    }

    pub(super) async fn connection_call(
        &self,
        ctx: &ToolCallContext,
        name: &str,
        arguments: Option<JsonObject>,
    ) -> Result<Value> {
        let args = Value::Object(arguments.unwrap_or_default());
        match name {
            "list_executors" => Ok(self.connections.routes.read().await.inventory()),
            "connect_executor" => {
                let req: Connect = serde_json::from_value(args.clone())?;
                req.socket_args()?;
                let parent = self.connections.routes.read().await.parent(&req)?;
                let default = *parent.permission.read().unwrap();
                let via = format!("{:?} ({})", parent.handle.name, parent.id);
                let title = format!(
                    "Connect {:?} via {} to {:?} (root {:?})",
                    req.name, via, req.uri, req.root
                );
                let choice = self
                    .select_approval(ctx, title, args, connection_options(default))
                    .await?;
                let permission = match choice.as_str() {
                    CONNECT_ASK => ExecutorPermission::Ask,
                    CONNECT_ALLOW => ExecutorPermission::Allow,
                    _ => bail!("Connection denied"),
                };
                self.connections
                    .attach_from(req, Attachment::Model(permission))
                    .await
            }
            "disconnect_executor" => {
                let req: Disconnect = serde_json::from_value(args.clone())?;
                let target = self
                    .connections
                    .routes
                    .read()
                    .await
                    .get(&req.executor)
                    .filter(|t| t.model_attached)
                    .context("unknown or user-managed executor")?;
                self.request_approval(
                    ctx,
                    format!(
                        "Disconnect {:?} ({}) and its descendants",
                        target.handle.name, target.id
                    ),
                    args,
                )
                .await?;
                let mut routes = self.connections.routes.write().await;
                ensure!(
                    routes.get(&req.executor).is_some_and(|t| t.model_attached),
                    "unknown or user-managed executor"
                );
                let removed = routes.remove(&req.executor);
                drop(routes);
                self.connections.refresh().await;
                Ok(json!({"disconnected":removed}))
            }
            _ => bail!("unknown connection tool"),
        }
    }
}

fn connection_options(default: ExecutorPermission) -> Vec<PermissionOption> {
    let ask = PermissionOption::new(
        CONNECT_ASK,
        "Connect and ask for each operation",
        PermissionOptionKind::AllowOnce,
    );
    let allow = PermissionOption::new(
        CONNECT_ALLOW,
        "Connect and allow all operations on this connection",
        PermissionOptionKind::AllowAlways,
    );
    let reject = PermissionOption::new("reject_once", "Reject", PermissionOptionKind::RejectOnce);
    match default {
        ExecutorPermission::Ask => vec![ask, allow, reject],
        ExecutorPermission::Allow => vec![allow, ask, reject],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool_router::params::ShellParams;
    use pretty_assertions::assert_eq;

    #[test]
    fn connection_permission_is_a_suggestion_only() {
        for (default, expected) in [
            (
                ExecutorPermission::Ask,
                [CONNECT_ASK, CONNECT_ALLOW, "reject_once"],
            ),
            (
                ExecutorPermission::Allow,
                [CONNECT_ALLOW, CONNECT_ASK, "reject_once"],
            ),
        ] {
            let options = connection_options(default);
            assert_eq!(
                options
                    .iter()
                    .map(|option| option.option_id.0.as_ref())
                    .collect::<Vec<_>>(),
                expected.to_vec()
            );
        }
    }

    #[test]
    fn via_and_explicit_targets_are_required() {
        let missing = json!({"uri":"unix:///tmp/sock","root":"/","name":"guest"});
        assert!(serde_json::from_value::<Connect>(missing).is_err());
        let empty = Routes::default().tools();
        assert_eq!(
            empty.iter().map(|t| t.name.as_ref()).collect::<Vec<_>>(),
            vec![
                "list_executors",
                "code",
                "search_tools",
                "call_tool",
                "list_mcp"
            ]
        );
        for tool in super::super::catalog::build_tools(&Routes::default()) {
            assert!(tool.input_schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("executor")));
        }
    }

    #[tokio::test]
    async fn private_routes_validate_roots_and_revoke_only_the_subtree() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let socket = tmp.path().join("executor.sock");
        let uri = format!("unix://{}", socket.display());
        let listener = uri.clone();
        let server =
            tokio::spawn(
                async move { galaxy_code_executor::run_main_with_listen_url(&listener).await },
            );
        timeout(Duration::from_secs(3), async {
            while !socket.exists() {
                assert!(!server.is_finished(), "failed to start test executor");
                tokio::task::yield_now().await;
            }
        })
        .await?;
        let connections = Arc::new(Connections {
            observers: Default::default(),
            routes: Arc::new(RwLock::new(Routes::default())),
            manager: Weak::new(),
            shutdown: Default::default(),
        });
        let request = |name: &str, via: &str| Connect {
            via: via.into(),
            name: name.into(),
            uri: uri.clone(),
            root: tmp.path().into(),
        };
        assert!(connections
            .attach(request("forbidden", SERVER))
            .await
            .is_err());
        let mut bad = request("bad", SERVER);
        bad.root.push("absent");
        assert!(connections
            .attach_from(bad, Attachment::User(FsRouter::executor_only()))
            .await
            .is_err());
        assert!(connections.attach(request("bad", "stale")).await.is_err());
        assert!(connections.attach(request("bad", "client")).await.is_err());
        assert_eq!(connections.routes.read().await.inventory(), json!([]));
        let host = connections
            .attach_from(
                request("host", SERVER),
                Attachment::User(FsRouter::executor_only()),
            )
            .await?;
        assert_eq!(host["detachable"], false);
        assert_eq!(host["permission"], "ask");
        let connect = connections
            .routes
            .read()
            .await
            .tools()
            .into_iter()
            .find(|t| t.name == "connect_executor")
            .unwrap();
        assert_eq!(
            connect.input_schema["required"],
            json!(["via", "name", "uri", "root"])
        );
        let parent = host["executor"].as_str().unwrap();
        assert!(connections.attach(request("host", SERVER)).await.is_err());
        let child = connections
            .attach_from(
                request("child", parent),
                Attachment::Model(ExecutorPermission::Allow),
            )
            .await?;
        assert_eq!(child["permission"], "allow");
        let id = child["executor"].as_str().unwrap();
        let nested = connections.attach(request("nested", id)).await?;
        let guest = connections
            .routes
            .read()
            .await
            .get(nested["executor"].as_str().unwrap())
            .unwrap();
        let result = guest
            .jobs
            .start(
                &guest.handle.client,
                ShellParams {
                    command: "printf nested > proof".into(),
                    workdir: None,
                    timeout_secs: Some(5),
                    yield_ms: None,
                    tty: None,
                },
                guest.root.clone(),
                &ToolCallContext::new("test".into(), None, None),
                tokio_util::sync::CancellationToken::new(),
            )
            .await?;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        assert_eq!(
            tokio::fs::read_to_string(tmp.path().join("proof")).await?,
            "nested"
        );
        use galaxy_code_executor_protocol::inspect::Inspect;
        use galaxy_code_executor_protocol::inspect::Matches;
        let path = guest.root.join("proof");
        assert_eq!(
            guest
                .handle
                .client
                .inspect(Inspect::Search {
                    path: path.clone(),
                    query: "nest".into()
                })
                .await?,
            Matches {
                lines: vec![format!("{}:1:nested", path.display())],
                truncated: false
            }
        );
        let sibling = connections.attach(request("sibling", parent)).await?;
        assert!(Routes::default().parent(&request("private", id)).is_err());
        let old = connections.routes.read().await.get(id).unwrap();
        old.handle.client.close();
        timeout(Duration::from_secs(3), async {
            while connections.routes.read().await.get(id).is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert_eq!(
            connections.routes.read().await.inventory(),
            json!([host, sibling])
        );
        let replacement = connections.attach(request("child", parent)).await?;
        assert_eq!(replacement["permission"], "ask");
        assert_ne!(replacement["executor"], child["executor"]);
        assert!(connections
            .routes
            .read()
            .await
            .get(nested["executor"].as_str().unwrap())
            .is_none());
        server.abort();
        Ok(())
    }
}
