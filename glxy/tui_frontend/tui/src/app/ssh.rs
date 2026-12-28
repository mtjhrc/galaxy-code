//! Interactive SSH belongs to the TUI. OpenSSH owns authentication on the
//! controlling terminal. Only executor protocol bytes enter the local socket.
use super::App;
use crate::acp_session::AcpSession;
use crate::tui;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use galaxy_code_protocol::ThreadId;
use glxy_sdk::custom_requests::ExecutorConnectRequest;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::UnixListener;
use tokio::process::Command;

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
        if !valid_destination(&destination) {
            self.chat_widget.add_error_message("Use /ssh [user@]host or a configured SSH alias. Enter credentials only at the SSH prompt.".into());
            return;
        }
        let result = tui
            .with_restored(tui::RestoreMode::Full, || async {
                writeln!(
                    std::io::stderr(),
                    "\nConnecting to {destination} with OpenSSH…"
                )?;
                attach(server, thread, &destination).await
            })
            .await;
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

fn valid_destination(destination: &str) -> bool {
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    match destination.split_once('@') {
        Some((user, host)) => valid(user) && valid(host),
        None => valid(destination),
    }
}

// The only substitution in this script is the locally measured byte count.
// The remote shell removes its private copy when the executor sees stdin EOF.
const DEPLOY: &str = r#"sh -c '
set -eu
umask 077
dir=$(mktemp -d "$HOME/.glxy-ssh.XXXXXXXX")
trap "rm -f \"\$dir/glxy\"; rmdir \"\$dir\"" EXIT
head -c SIZE > "$dir/glxy"
test "$(wc -c < "$dir/glxy")" -eq SIZE
chmod 700 "$dir/glxy"
printf "glxy-ready %s\n" "$HOME"
"$dir/glxy" executor --listen stdio://
'"#;

async fn attach(server: &AcpSession, thread: ThreadId, destination: &str) -> Result<()> {
    let dir = tempfile::Builder::new().prefix("glxy-ssh-").tempdir()?;
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    let path = dir.path().join("executor.sock");
    let listener = UnixListener::bind(&path)?;
    let mut binary = tokio::fs::File::open(std::env::current_exe()?).await?;
    let size = binary.metadata().await?.len();
    let mut ssh = Command::new("ssh")
        .args([
            "-T",
            "-a",
            "-x",
            "-S",
            "none",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "PermitLocalCommand=no",
            "-o",
            "RemoteCommand=none",
            "--",
            destination,
        ])
        .arg(DEPLOY.replace("SIZE", &size.to_string()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .context("could not launch OpenSSH")?;
    let mut input = ssh.stdin.take().context("missing SSH input")?;
    let mut output = BufReader::new(ssh.stdout.take().context("missing SSH output")?);
    let sent = tokio::io::copy(&mut binary, &mut input)
        .await
        .context("SSH authentication or upload failed. Check the OpenSSH terminal output")?;
    ensure!(sent == size, "incomplete executor upload");
    let mut line = String::new();
    tokio::time::timeout(
        Duration::from_secs(30),
        (&mut output).take(4096).read_line(&mut line),
    )
    .await??;
    let home = line
        .strip_suffix('\n')
        .and_then(|s| s.strip_prefix("glxy-ready "))
        .filter(|s| s.starts_with('/') && !s.chars().any(char::is_control))
        .context("remote bootstrap failed or unexpected shell output")?;
    let request = ExecutorConnectRequest {
        session_id: thread.to_string(),
        name: destination.to_owned(),
        uri: format!("unix://{}", path.display()),
        root: Some(PathBuf::from(home)),
        mounts: Vec::new(),
    };

    // Serve exactly one connection. Removing the socket after accept prevents
    // reuse. Dropping the session route closes the pipe and the remote executor.
    let bridge = tokio::spawn(async move {
        let (mut stream, _) =
            tokio::time::timeout(Duration::from_secs(15), listener.accept()).await??;
        drop(listener);
        drop(dir);
        let (mut reader, mut writer) = stream.split();
        let result = tokio::select! {
            result = tokio::io::copy(&mut reader, &mut input) => result,
            result = tokio::io::copy(&mut output, &mut writer) => result,
        };
        drop(stream);
        input.shutdown().await?;
        drop(input);
        let status = tokio::time::timeout(Duration::from_secs(10), ssh.wait()).await??;
        result?;
        ensure!(status.success(), "OpenSSH exited with {status}");
        Ok::<_, anyhow::Error>(())
    });
    let result = server.request_handle().send_request(request).await;
    if result.is_err() && !bridge.is_finished() {
        bridge.abort();
    }
    tokio::spawn(async move {
        match bridge.await {
            Ok(Ok(())) => {}
            Err(err) if err.is_cancelled() => {}
            Ok(Err(err)) => tracing::warn!("SSH executor disconnected: {err}"),
            Err(err) => tracing::warn!("SSH bridge failed: {err}"),
        }
    });
    result.context("cannot attach remote executor. Check binary compatibility and that the session server can access the TUI socket")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accepts_a_destination() {
        for valid in ["alice@othermachine.example", "my-box", "192.0.2.1"] {
            assert!(valid_destination(valid));
        }
        for invalid in [
            "",
            "-oProxyCommand=foo",
            "a@b@c",
            "a:password@host",
            "host command",
            "host\n",
            "@host",
            "host;echo",
        ] {
            assert!(!valid_destination(invalid));
        }
    }
}
