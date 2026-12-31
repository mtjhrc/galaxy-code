//! ACP negotiation and dispatch belong to one transport connection.
//! The server may outlive that connection and serve different clients.
use super::*;
use agent_client_protocol::v1::schema::ClientCapabilities;
use std::sync::OnceLock;

pub(super) struct ConnectedClient {
    pub(super) cx: ConnectionTo<Client>,
    pub(super) capabilities: ClientCapabilities,
}

#[derive(Clone)]
pub(super) struct GlxyAcpHandler {
    agent: Arc<GlxyAcpAgent>,
    client: Arc<OnceLock<Arc<ConnectedClient>>>,
}

impl GlxyAcpHandler {
    pub(super) fn new(agent: Arc<GlxyAcpAgent>) -> Self {
        Self {
            agent,
            client: Default::default(),
        }
    }

    fn initialize(
        &self,
        cx: ConnectionTo<Client>,
        args: InitializeRequest,
    ) -> Result<InitializeResponse, agent_client_protocol::Error> {
        debug!(?args, "initialize request");

        let enabled = args.client_capabilities.subagents.is_some();
        self.client
            .set(Arc::new(ConnectedClient {
                cx,
                capabilities: args.client_capabilities,
            }))
            .map_err(|_| {
                agent_client_protocol::Error::invalid_request()
                    .data("connection already initialized")
            })?;

        let capabilities = AgentCapabilities::new()
            .load_session(true)
            .session_capabilities(
                SessionCapabilities::new()
                    .list(SessionListCapabilities::new())
                    .delete(SessionDeleteCapabilities::new())
                    .fork(SessionForkCapabilities::new())
                    .close(SessionCloseCapabilities::new()),
            )
            .prompt_capabilities(
                PromptCapabilities::new()
                    .image(true)
                    .audio(false)
                    .embedded_context(true),
            )
            .mcp_capabilities(McpCapabilities::new().http(true));
        let capabilities = if enabled {
            capabilities.meta(broker::metadata())
        } else {
            capabilities
        };
        Ok(InitializeResponse::new(ProtocolVersion::V1).agent_capabilities(capabilities))
    }
}

impl HandleDispatchFrom<Client> for GlxyAcpHandler {
    fn describe_chain(&self) -> impl std::fmt::Debug {
        "glxy-acp"
    }

    fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        cx: ConnectionTo<Client>,
    ) -> impl std::future::Future<Output = Result<Handled<Dispatch>, agent_client_protocol::Error>> + Send
    {
        let handler = self.clone();

        // The MatchDispatchFrom chain produces an ~85KB async state machine.
        // Box::pin moves it to the heap so it doesn't overflow the tokio worker stack.
        Box::pin(async move {
            let message = match MatchDispatchFrom::new(message, &cx)
                .if_request(
                    |req: InitializeRequest, responder: Responder<InitializeResponse>| async {
                        responder.respond_with_result(handler.initialize(cx.clone(), req))
                    },
                )
                .await
                .done()?
            {
                Handled::Yes => return Ok(Handled::Yes),
                Handled::No { message, .. } => message,
            };
            let Some(client) = handler.client.get() else {
                if let Dispatch::Request(_, responder) = message {
                    responder.respond_with_error(
                        agent_client_protocol::Error::invalid_request()
                            .data("initialize this connection first"),
                    )?;
                }
                return Ok(Handled::Yes);
            };
            let agent = &handler.agent;
            let session_id = match &message {
                Dispatch::Request(req, _) => req.params.get("sessionId").and_then(|id| id.as_str()),
                Dispatch::Notification(_) | Dispatch::Response(..) => None,
            };
            let reason = if let Some(id) = session_id {
                if agent
                    .thread_manager
                    .is_child(id)
                    .await
                    .map_err(broker::internal)?
                {
                    Some("address children through the root session")
                } else if agent
                    .sessions
                    .lock()
                    .await
                    .get(id)
                    .is_some_and(|s| !s.endpoint.owns(client) && (s.endpoint.attached() || !matches!(&message, Dispatch::Request(req,_) if req.method=="session/load")))
                {
                    Some("session attached to another client")
                } else {
                    None
                }
            } else {
                None
            };
            let message = match (reason, message) {
                (Some(reason), Dispatch::Request(_, responder)) => {
                    responder.respond_with_error(
                        agent_client_protocol::Error::invalid_request().data(reason),
                    )?;
                    return Ok(Handled::Yes);
                }
                (_, message) => message,
            };
            MatchDispatchFrom::new(message, &cx)
                .if_request(
                    |req: DeleteSessionRequest, responder: Responder<DeleteSessionResponse>| async {
                        let agent = Arc::clone(agent);
                        cx.spawn(async move{responder.respond_with_result(agent.on_delete_session(req).await)})
                    },
                )
                .await
                .if_request(
                    |req: NewSessionRequest, responder: Responder<NewSessionResponse>| async {
                        let agent = Arc::clone(agent);
                        let client = client.clone();
                        cx.spawn(async move{responder.respond_with_result(agent.on_new_session(&client, req).await)})
                    },
                )
                .await
                .if_request(
                    |req: LoadSessionRequest, responder: Responder<LoadSessionResponse>| async {
                        let agent = Arc::clone(agent);
                        let client = client.clone();
                        cx.spawn(async move {
                            let _loading=agent.loading.lock().await;
                            let root=req.session_id.0.to_string();
                            match agent.on_load_session(&client, req).await {
                                Ok((response,restored)) => {
                                    responder.respond(response)?;
                                    if restored {agent.resume_team(&root).await?;}
                                }
                                Err(e) => {
                                    responder.respond_with_error(e)?;
                                }
                            }
                            Ok(())
                        })?;
                        Ok(())
                    },
                )
                .await
                .if_request(
                    |req: PromptRequest, responder: Responder<PromptResponse>| async {
                        let agent = Arc::clone(agent);
                        let turn=tokio::spawn(async move {agent.on_prompt(req).await});
                        cx.spawn(async move {
                            match turn.await.map_err(broker::internal)? {
                                Ok(response) => {
                                    responder.respond(response)?;
                                }
                                Err(e) => {
                                    responder.respond_with_error(e)?;
                                }
                            }
                            Ok(())
                        })?;
                        Ok(())
                    },
                )
                .await
                .if_notification(|notif: CancelNotification| async { agent.on_cancel(client, notif).await })
                .await
                .if_request({
                    let agent = Arc::clone(agent);
                    let cx = cx.clone();
                    |req: SetSessionConfigOptionRequest, responder: Responder<SetSessionConfigOptionResponse>| async move {
                        let value_id = req.value.as_value_id()
                            .ok_or_else(|| agent_client_protocol::Error::invalid_params().data("Expected a value ID"))?
                            .clone();
                        let session_id = req.session_id.clone();
                        match req.config_id.0.as_ref() {
                            "provider" => {
                                match agent.update_provider(&session_id.0, &value_id.0, None, None, None).await {
                                    Ok(_) => {}
                                    Err(e) => { responder.respond_with_error(e)?; return Ok(()); }
                                }
                            }
                            "model" => {
                                match agent.on_set_model(&session_id.0, &value_id.0).await {
                                    Ok(_) => {}
                                    Err(e) => { responder.respond_with_error(e)?; return Ok(()); }
                                }
                            }
                            other => {
                                responder.respond_with_error(
                                    agent_client_protocol::Error::invalid_params().data(format!("Unsupported config option: {}", other))
                                )?;
                                return Ok(());
                            }
                        }
                        let (notification, config_options) = agent.build_config_update(&session_id).await?;
                        cx.send_notification(notification)?;
                        responder.respond(SetSessionConfigOptionResponse::new(config_options))?;
                        Ok(())
                    }
                })
                .await
                .if_request({
                    let agent = Arc::clone(agent);
                    |req: ListSessionsRequest, responder: Responder<ListSessionsResponse>| async move {
                        responder.respond_with_result(agent.on_list_sessions(req).await)
                    }
                })
                .await
                .if_request({
                    let agent = Arc::clone(agent);
                    let connection=cx.clone();
                    |req: CloseSessionRequest, responder: Responder<CloseSessionResponse>| async move {
                        connection.spawn(async move{responder.respond_with_result(agent.on_close_session(&req.session_id.0).await)})
                    }
                })
                .await
                .if_request({
                    let agent = Arc::clone(agent);
                    let client = client.clone();
                    |req: ForkSessionRequest, responder: Responder<ForkSessionResponse>| async move {
                        responder.respond_with_result(agent.on_fork_session(&client, req).await)
                    }
                })
                .await
                .otherwise({
                    let agent = Arc::clone(agent);
                    |message: Dispatch| async move {
                        match message {
                            Dispatch::Request(req, responder) => {
                                use agent_client_protocol::JsonRpcMessage;
                                // These operations can issue reverse stream requests. Keep
                                // dispatch available to route their replies during the handshake.
                                if ArchiveSessionRequest::matches_method(&req.method) || ExecutorChangeDirRequest::matches_method(&req.method) || ExecutorStartRequest::matches_method(&req.method) || DynamicMcpRequest::matches_method(&req.method) {
                                    cx.spawn(async move {
                                        responder.respond_with_result(agent.handle_custom_request(&req.method, req.params).await)
                                    })?;
                                    return Ok(());
                                }
                                match agent.handle_custom_request(&req.method, req.params).await {
                                    Ok(json) => responder.respond(json)?,
                                    Err(e) => responder.respond_with_error(e)?,
                                }
                                Ok(())
                            }
                            Dispatch::Response(result, router) => {
                                debug!(method = %router.method(), id = %router.id(), ok = result.is_ok(), "routing response");
                                router.route_with_result(result)?;
                                Ok(())
                            }
                            Dispatch::Notification(notif) => {
                                debug!(method = %notif.method, "unhandled notification");
                                Ok(())
                            }
                        }
                    }
                })
                .await
                .map(|()| Handled::Yes)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::json;
    use serde_json::Value;
    use tokio::io::AsyncBufReadExt;
    use tokio::io::AsyncWriteExt;
    use tokio::io::BufReader;
    use tokio::io::DuplexStream;
    use tokio_util::compat::TokioAsyncReadCompatExt;
    use tokio_util::compat::TokioAsyncWriteCompatExt;

    fn connect(agent: Arc<GlxyAcpAgent>) -> BufReader<DuplexStream> {
        let (peer, server) = tokio::io::duplex(65536);
        let (read, write) = tokio::io::split(server);
        tokio::spawn(serve(agent, read.compat(), write.compat_write()));
        BufReader::new(peer)
    }

    async fn request(peer: &mut BufReader<DuplexStream>, method: &str, params: Value) -> Value {
        let req = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        peer.write_all(format!("{req}\n").as_bytes()).await.unwrap();
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            peer.read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    #[tokio::test]
    async fn clients_on_one_server_negotiate_and_switch_sessions_independently() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::write(
            root.join(glxy::config::base::BACKEND_CONFIG_FILE),
            "provider='openai'\nmodel='test'\n",
        )
        .unwrap();
        let server = Arc::new(
            GlxyAcpAgent::new(
                Arc::new(|_, _, _| {
                    Box::pin(async { anyhow::bail!("no inference in connection test") })
                }),
                root.clone(),
                root.clone(),
                true,
            )
            .await
            .unwrap(),
        );
        let mut laptop = connect(server.clone());
        let mut phone = connect(server.clone());
        assert!(request(&mut phone, "session/list", json!({})).await["error"].is_object());
        let basic = json!({"protocolVersion":1,"clientCapabilities":{}});
        let rich = json!({"protocolVersion":1,"clientCapabilities":{"subagents":{},"fs":{"readTextFile":true}}});
        let response = request(&mut laptop, "initialize", rich).await;
        assert_eq!(
            response["result"]["agentCapabilities"]["_meta"]["glxy/agentMessage"],
            json!(1)
        );
        assert!(request(&mut laptop, "initialize", basic.clone()).await["error"].is_object());
        let response = request(&mut phone, "initialize", basic).await;
        assert!(response["result"].is_object(), "{response}");
        assert!(response["result"]["agentCapabilities"]["_meta"].is_null());
        let params = json!({"cwd":root,"mcpServers":[]});
        let first = request(&mut laptop, "session/new", params.clone()).await;
        let second = request(&mut phone, "session/new", params).await;
        let a = first["result"]["sessionId"].as_str().unwrap();
        let b = second["result"]["sessionId"].as_str().unwrap();
        let sessions = server.sessions.lock().await;
        assert!(sessions[a].broker.is_some());
        assert!(sessions[a].endpoint.fs().unwrap().read_text_file);
        assert!(sessions[b].broker.is_none());
        assert!(!sessions[b].endpoint.fs().unwrap().read_text_file);
        drop(sessions);
        let close = json!({"sessionId":a});
        assert!(request(&mut phone, "session/close", close.clone()).await["error"].is_object());
        assert!(server.has_session(a).await);
        assert_eq!(
            request(&mut laptop, "session/close", close).await,
            json!({"jsonrpc":"2.0","id":1,"result":{}})
        );
        assert!(!server.has_session(a).await);
        assert!(server.has_session(b).await);
    }
}
