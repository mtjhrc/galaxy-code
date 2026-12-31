//! Keep SSH interaction out of the composer, transcript and model input.
use super::App;
use crate::acp_session::AcpSession;
use crate::tui;
use anyhow::Result;
use anyhow::ensure;
use galaxy_code_protocol::ThreadId;
use glxy_sdk::custom_requests::ExecutorStart;
use glxy_sdk::custom_requests::ExecutorStartRequest;
use std::io::Write;

pub(super) async fn attach(
    tui: &mut tui::Tui,
    server: &AcpSession,
    thread: ThreadId,
    destination: String,
) -> Result<()> {
    ensure!(
        glxy_sdk::custom_requests::valid_ssh_destination(&destination),
        "expected [user@]host or OpenSSH alias"
    );
    let request = ExecutorStartRequest {
        session_id: thread.to_string(),
        name: destination.clone(),
        target: ExecutorStart::Ssh(destination.clone()),
    };
    tui.with_restored(tui::RestoreMode::Full, || async {
        writeln!(
            std::io::stderr(),
            "\nConnecting from the session server to {destination} with OpenSSH…"
        )?;
        server
            .request_handle()
            .start_ssh(request, |prompt| {
                let terminal = console::Term::stderr();
                if !terminal.is_term() {
                    return Err(std::io::Error::other("SSH input requires a terminal"));
                }
                let text: String = prompt
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\n')
                    .collect();
                terminal.write_str(&text)?;
                terminal.read_secure_line()
            })
            .await?;
        Ok(())
    })
    .await
}

impl App {
    pub(super) async fn connect_ssh(
        &mut self,
        tui: &mut tui::Tui,
        server: &AcpSession,
        thread: ThreadId,
        destination: String,
    ) {
        if self.current_displayed_thread_id() != Some(thread) {
            return;
        }
        let result = attach(tui, server, thread, destination.clone()).await;
        match result {
            Ok(()) => self.chat_widget.add_info_message(
                format!("Connected executor '{destination}' over SSH. Approval is set to Ask."),
                None,
            ),
            Err(err) => self
                .chat_widget
                .add_error_message(format!("/ssh failed: {err:#}")),
        }
        tui.frame_requester().schedule_frame();
    }
}
