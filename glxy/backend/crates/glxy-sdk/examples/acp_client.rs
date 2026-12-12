//! Send one prompt to a running glxy session server over a Unix socket.
//!
//! After configuring a provider with `glxy setup`, start `glxy session --socket "$SOCKET"`
//! in another terminal. Use the same socket path for this client. The server
//! accepts a single connection, so start a fresh instance for each run.
//!
//! ```bash
//! cargo run -p glxy-sdk --example acp_client -- "$SOCKET" "What is 2 + 2?"
//! ```
//!
//! The example cancels every permission request it receives.

use glxy_sdk::custom_requests::GetExtensionsRequest;
use sacp::schema::ContentBlock;
use sacp::schema::ContentChunk;
use sacp::schema::InitializeRequest;
use sacp::schema::NewSessionRequest;
use sacp::schema::PromptRequest;
use sacp::schema::ProtocolVersion;
use sacp::schema::RequestPermissionOutcome;
use sacp::schema::RequestPermissionRequest;
use sacp::schema::RequestPermissionResponse;
use sacp::schema::SessionNotification;
use sacp::schema::SessionUpdate;
use sacp::Client;
use tokio::net::UnixStream;
use tokio_util::compat::TokioAsyncReadCompatExt;
use tokio_util::compat::TokioAsyncWriteCompatExt;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [socket, prompt] = args.as_slice() else {
        return Err("Usage: acp_client SOCKET PROMPT".into());
    };
    let prompt = prompt.to_str().ok_or("The prompt must be valid UTF-8")?;
    if prompt.trim().is_empty() {
        return Err("The prompt must contain text".into());
    }
    let cwd = std::env::current_dir()?;
    let (reader, writer) = UnixStream::connect(socket).await?.into_split();
    let transport = sacp::ByteStreams::new(writer.compat_write(), reader.compat());

    let response = Client
        .builder()
        .name("acp-client-example")
        .on_receive_notification(
            async |notification: SessionNotification, _cx| {
                if let SessionUpdate::AgentMessageChunk(ContentChunk {
                    content: ContentBlock::Text(text),
                    ..
                }) = notification.update
                {
                    print!("{}", text.text);
                }
                Ok(())
            },
            sacp::on_receive_notification!(),
        )
        .on_receive_request(
            async |_request: RequestPermissionRequest, responder, _cx| {
                responder.respond(RequestPermissionResponse::new(
                    RequestPermissionOutcome::Cancelled,
                ))
            },
            sacp::on_receive_request!(),
        )
        .connect_with(transport, async move |cx| {
            cx.send_request(InitializeRequest::new(ProtocolVersion::LATEST))
                .block_task()
                .await?;
            let extensions = cx
                .send_request(GetExtensionsRequest {})
                .block_task()
                .await?;
            eprintln!("Configured extensions: {}", extensions.extensions.len());

            let session = cx
                .send_request(NewSessionRequest::new(cwd))
                .block_task()
                .await?;
            cx.send_request(PromptRequest::new(session.session_id, vec![prompt.into()]))
                .block_task()
                .await
        })
        .await?;
    println!();
    eprintln!("Stop reason: {:?}", response.stop_reason);
    Ok(())
}
