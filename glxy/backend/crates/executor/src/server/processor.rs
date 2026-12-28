use std::sync::Arc;

use galaxy_code_executor_protocol::CHANNEL_CAPACITY;
use galaxy_code_executor_protocol::JsonRpcConnection;
use galaxy_code_executor_protocol::JsonRpcConnectionEvent;
use tokio::sync::mpsc;
use tracing::debug;
use tracing::warn;

use crate::rpc::RpcNotificationSender;
use crate::rpc::RpcServerOutboundMessage;
use crate::rpc::encode_server_message;
use crate::rpc::invalid_request;
use crate::rpc::method_not_found;
use crate::server::ExecServerHandler;
use crate::server::registry::build_router;

pub(crate) async fn run_connection(connection: JsonRpcConnection) {
    let router = Arc::new(build_router());
    let (json_outgoing_tx, mut incoming_rx, connection_tasks) = connection.into_parts();
    let (outgoing_tx, mut outgoing_rx) =
        mpsc::channel::<RpcServerOutboundMessage>(CHANNEL_CAPACITY);
    let notifications = RpcNotificationSender::new(outgoing_tx.clone());
    let handler = Arc::new(ExecServerHandler::new(notifications));

    let outbound_task = tokio::spawn(async move {
        while let Some(message) = outgoing_rx.recv().await {
            let json_message = match encode_server_message(message) {
                Ok(json_message) => json_message,
                Err(err) => {
                    warn!("failed to serialize executor outbound message: {err}");
                    break;
                }
            };
            if json_outgoing_tx.send(json_message).await.is_err() {
                break;
            }
        }
    });

    let mut relays = tokio::task::JoinSet::new();
    // Process inbound events sequentially to preserve initialize/initialized ordering.
    while let Some(event) = incoming_rx.recv().await {
        match event {
            JsonRpcConnectionEvent::MalformedMessage { reason } => {
                warn!("ignoring malformed executor message: {reason}");
                if outgoing_tx
                    .send(RpcServerOutboundMessage::Error {
                        request_id: galaxy_code_acp_protocol::RequestId::Integer(-1),
                        error: invalid_request(reason),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            JsonRpcConnectionEvent::Message(message) => match message {
                galaxy_code_acp_protocol::JSONRPCMessage::Request(request) => {
                    if let Some(route) = router.request_route(request.method.as_str()) {
                        // Reads can wait indefinitely. Keep the parent and sibling streams live.
                        if request.method == galaxy_code_executor_protocol::relay::METHOD {
                            while relays.try_join_next().is_some() {}
                            if relays.len() >= 4 * galaxy_code_executor_protocol::relay::MAX_STREAMS
                            {
                                warn!("closing executor connection with excessive relay requests");
                                break;
                            }
                            let response = route(handler.clone(), request);
                            let tx = outgoing_tx.clone();
                            relays.spawn(async move {
                                let _ = tx.send(response.await).await;
                            });
                            continue;
                        }
                        let message = route(handler.clone(), request).await;
                        if outgoing_tx.send(message).await.is_err() {
                            break;
                        }
                    } else if outgoing_tx
                        .send(RpcServerOutboundMessage::Error {
                            request_id: request.id,
                            error: method_not_found(format!(
                                "executor stub does not implement `{}` yet",
                                request.method
                            )),
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                galaxy_code_acp_protocol::JSONRPCMessage::Notification(notification) => {
                    let Some(route) = router.notification_route(notification.method.as_str())
                    else {
                        warn!(
                            "closing executor connection after unexpected notification: {}",
                            notification.method
                        );
                        break;
                    };
                    if let Err(err) = route(handler.clone(), notification).await {
                        warn!("closing executor connection after protocol error: {err}");
                        break;
                    }
                }
                galaxy_code_acp_protocol::JSONRPCMessage::Response(response) => {
                    warn!(
                        "closing executor connection after unexpected client response: {:?}",
                        response.id
                    );
                    break;
                }
                galaxy_code_acp_protocol::JSONRPCMessage::Error(error) => {
                    warn!(
                        "closing executor connection after unexpected client error: {:?}",
                        error.id
                    );
                    break;
                }
            },
            JsonRpcConnectionEvent::Disconnected { reason } => {
                if let Some(reason) = reason {
                    debug!("executor connection disconnected: {reason}");
                }
                break;
            }
        }
    }

    relays.shutdown().await;
    handler.shutdown().await;
    drop(handler);
    drop(outgoing_tx);
    for task in connection_tasks {
        task.abort();
        let _ = task.await;
    }
    // Exited processes retain notification senders for 30 seconds. Once the
    // transport is closed there is no peer left to receive those notifications.
    outbound_task.abort();
    let _ = outbound_task.await;
}
