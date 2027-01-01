//! User-requested, session-owned stdio executors. The model socket tool
//! cannot invoke either process launcher.
use crate::server::Endpoint;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::ExecServerClientConnectOptions;
use galaxy_code_executor_protocol::JsonRpcConnection;
use glxy_sdk::custom_requests::ExecutorStart;
use glxy_sdk::custom_requests::ExecutorStartRequest;
use glxy_sdk::custom_requests::SshPromptRequest;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::process::Command;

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

pub(super) async fn start(
    req: &ExecutorStartRequest,
    endpoint: &Endpoint,
) -> Result<(ExecServerClient, PathBuf, String)> {
    let mut auth = None;
    let (mut command, uri) = match &req.target {
        ExecutorStart::Here(path) => {
            ensure!(
                path.is_absolute(),
                "expected absolute server working directory"
            );
            // A rebuild can unlink the running server's executable. Execute
            // the live image directly without resolving its former pathname.
            #[cfg(target_os = "linux")]
            let mut command = Command::new("/proc/self/exe");
            #[cfg(not(target_os = "linux"))]
            let mut command = Command::new(std::env::current_exe()?);
            // A persistent server can have provider keys and an SSH agent
            // in its environment. Do not copy those into model commands.
            command.env_clear();
            for key in [
                "HOME",
                "USER",
                "LOGNAME",
                "SHELL",
                "PATH",
                "LANG",
                "LC_ALL",
                "LC_CTYPE",
                "TZ",
                "TERM",
                "TMPDIR",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_STATE_HOME",
                "XDG_CACHE_HOME",
                "XDG_RUNTIME_DIR",
            ] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
            command
                .current_dir(path)
                .args(["executor", "--listen", "stdio://"]);
            (command, "stdio://".to_owned())
        }
        ExecutorStart::Ssh(destination) => {
            ensure!(
                glxy_sdk::custom_requests::valid_ssh_destination(destination),
                "expected [user@]host or OpenSSH alias"
            );
            let exe = std::env::current_exe()?;
            let binary = tokio::fs::File::open(&exe).await?;
            let size = binary.metadata().await?.len();
            let dir = tempfile::Builder::new().prefix("glxy-ssh-").tempdir()?;
            let helper = dir.path().join("glxy-askpass");
            std::os::unix::fs::symlink(&exe, &helper)?;
            let listener = tokio::net::UnixListener::bind(dir.path().join("prompt.sock"))?;
            let mut command = Command::new("ssh");
            command
                .env("SSH_ASKPASS", helper)
                .env("SSH_ASKPASS_REQUIRE", "force")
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
                .arg(DEPLOY.replace("SIZE", &size.to_string()));
            auth = Some((dir, listener, binary, size, destination));
            (command, format!("ssh://{destination}"))
        }
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| match &req.target {
            ExecutorStart::Here(path) => format!("launching local executor in {}", path.display()),
            ExecutorStart::Ssh(_) => "launching SSH executor transport".to_owned(),
        })?;
    let mut input = child.stdin.take().context("missing executor input")?;
    let mut output = BufReader::new(child.stdout.take().context("missing executor output")?);
    let root = if let Some((_dir, listener, mut binary, size, destination)) = auth {
        let cx = endpoint.connection()?;
        let deploy = async {
            let sent = tokio::io::copy(&mut binary, &mut input)
                .await
                .context("SSH authentication or deployment failed")?;
            ensure!(sent == size, "incomplete executor upload");
            let mut line = String::new();
            (&mut output).take(4096).read_line(&mut line).await?;
            let home = line
                .strip_suffix('\n')
                .and_then(|s| s.strip_prefix("glxy-ready "))
                .filter(|s| s.starts_with('/') && !s.chars().any(char::is_control))
                .context("SSH authentication or remote bootstrap failed")?;
            Ok::<_, anyhow::Error>(PathBuf::from(home))
        };
        let prompts = async {
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(pair) => pair,
                    Err(err) => break Err::<PathBuf, anyhow::Error>(err.into()),
                };
                let mut prompt = String::new();
                (&mut stream).take(8192).read_to_string(&mut prompt).await?;
                ensure!(prompt.len() < 8192, "SSH prompt too long");
                let response = cx
                    .send_request(SshPromptRequest {
                        session_id: req.session_id.clone(),
                        destination: destination.clone(),
                        prompt,
                    })
                    .block_task()
                    .await?;
                ensure!(
                    !response.answer.contains(['\n', '\r']),
                    "invalid SSH answer"
                );
                stream.write_all(response.answer.as_bytes()).await?;
                stream.write_all(b"\n").await?;
            }
        };
        tokio::select! {
            result=deploy=>result?,
            result=prompts=>result?,
            _=cx.incoming_closed()=>anyhow::bail!("SSH client disconnected"),
            _=tokio::time::sleep(Duration::from_secs(180))=>anyhow::bail!("SSH setup timed out"),
        }
    } else {
        let ExecutorStart::Here(path) = &req.target else {
            anyhow::bail!("missing SSH setup")
        };
        path.clone()
    };
    let client = ExecServerClient::connect(
        JsonRpcConnection::from_stream(output, input, uri.clone()),
        ExecServerClientConnectOptions {
            client_name: "session-server".into(),
            initialize_timeout: Duration::from_secs(10),
        },
    )
    .await?;
    let mut lifetime = client.connection_lifetime();
    tokio::spawn(async move {
        tokio::select! {
            status=child.wait()=>if let Err(err)=status {tracing::warn!(%err,"failed to reap executor")},
            _=lifetime.changed()=>{
                match tokio::time::timeout(Duration::from_secs(5),child.wait()).await{
                    Ok(Ok(_))=>{},
                    Ok(Err(err))=>tracing::warn!(%err,"failed to wait for executor"),
                    Err(_)=>if let Err(err)=child.kill().await {tracing::warn!(%err,"failed to stop executor");},
                }
            }
        }
    });
    Ok((client, root, uri))
}
