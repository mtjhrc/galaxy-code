//! Each managed command gets a private listener. The helper owns the file,
//! and the executor owns the draft and the lifetime of its opaque reference.
mod helper;
pub use helper::run_editor_if_requested;

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use galaxy_code_executor_protocol::editor::Draft;
use galaxy_code_executor_protocol::editor::EditorAction;
use galaxy_code_executor_protocol::editor::EditorInfo;
use galaxy_code_executor_protocol::editor::Operation;
use galaxy_code_executor_protocol::editor::Reply;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;
use tokio::net::UnixStream;
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::sync::watch;
use tokio::time::timeout;

const HELPER: &str = "glxy-editor";
const SOCKET: &str = "editor.sock";
const MAX_TEXT: usize = 1024 * 1024;
const MAX_FRAME: usize = 8 * MAX_TEXT;
const HANDSHAKE: Duration = Duration::from_secs(10);

#[derive(Deserialize, Serialize)]
struct Open {
    original: PathBuf,
    content: String,
}

#[derive(Deserialize, Serialize)]
enum Finish {
    Save(String),
    Abort,
}

fn validate(content: &str) -> io::Result<()> {
    if content.len() > MAX_TEXT || content.contains('\0') {
        return Err(io::Error::other(
            "expected a UTF-8 text file up to 1 MiB without NUL bytes",
        ));
    }
    Ok(())
}

async fn send(stream: &mut UnixStream, message: &impl Serialize) -> io::Result<()> {
    let frame = serde_json::to_vec(message)?;
    if frame.len() > MAX_FRAME {
        return Err(io::Error::other("editor message too large"));
    }
    stream.write_u32(frame.len() as u32).await?;
    stream.write_all(&frame).await
}

async fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let size = stream.read_u32().await? as usize;
    if size > MAX_FRAME {
        return Err(io::Error::other("editor message too large"));
    }
    let mut frame = vec![0; size];
    stream.read_exact(&mut frame).await?;
    Ok(serde_json::from_slice(&frame)?)
}

pub(crate) struct Editor {
    dir: tempfile::TempDir,
    task: tokio::task::JoinHandle<()>,
    pending: watch::Receiver<Option<Pending>>,
}

#[derive(Clone)]
pub(crate) struct Pending {
    info: EditorInfo,
    sender: mpsc::Sender<Call>,
}

struct Call {
    operation: Operation,
    done: oneshot::Sender<Result<Reply, String>>,
}

impl Pending {
    pub(crate) async fn request(&self, operation: Operation) -> Result<Reply, String> {
        let (done, reply) = oneshot::channel();
        self.sender
            .try_send(Call { operation, done })
            .map_err(|err| err.to_string())?;
        reply
            .await
            .map_err(|_| "editor disconnected, operation outcome unknown".to_owned())?
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Editor {
    pub(crate) fn new(notify: Arc<Notify>) -> io::Result<Self> {
        // Keep the command shell-safe and below the Unix socket path limit.
        let dir = tempfile::Builder::new()
            .prefix("glxy-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        std::os::unix::fs::symlink(std::env::current_exe()?, dir.path().join(HELPER))?;
        let listener = UnixListener::bind(dir.path().join(SOCKET))?;
        let (state, pending) = watch::channel(None);
        let task = tokio::spawn(async move {
            loop {
                let stream = match listener.accept().await {
                    Ok((stream, _)) => stream,
                    Err(err) => {
                        tracing::warn!(%err, "editor listener failed");
                        break;
                    }
                };
                if let Err(err) = serve(stream, &state, &notify).await {
                    tracing::warn!(%err, "editor helper disconnected");
                }
                state.send_replace(None);
            }
        });
        Ok(Self { dir, pending, task })
    }

    pub(crate) fn configure(&self, env: &mut HashMap<String, String>) {
        let path = self.dir.path().join(HELPER).display().to_string();
        for variable in ["EDITOR", "VISUAL", "GIT_EDITOR", "GIT_SEQUENCE_EDITOR"] {
            env.insert(variable.into(), path.clone());
        }
    }

    pub(crate) fn info(&self) -> Option<EditorInfo> {
        self.pending
            .borrow()
            .as_ref()
            .map(|pending| pending.info.clone())
    }

    pub(crate) fn lookup(&self, path: &str) -> Option<Pending> {
        self.pending
            .borrow()
            .as_ref()
            .filter(|pending| pending.info.path == path)
            .cloned()
    }
}

async fn serve(
    mut stream: UnixStream,
    state: &watch::Sender<Option<Pending>>,
    notify: &Notify,
) -> io::Result<()> {
    let Open { original, content } = timeout(HANDSHAKE, receive(&mut stream)).await??;
    validate(&content)?;
    if !original.is_absolute() || original.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(io::Error::other("invalid editor target"));
    }
    let label: String = original
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("expected an editor filename"))?
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let path = format!("editor://{}/{label}", uuid::Uuid::now_v7());
    let mut draft = Draft {
        content,
        revision: 0,
    };
    let (sender, mut calls) = mpsc::channel(8);
    state.send_replace(Some(Pending {
        info: EditorInfo { original, path },
        sender,
    }));
    notify.notify_one();
    loop {
        let mut byte = [0];
        let Call { operation, done } = tokio::select! {
            _ = stream.read(&mut byte) => return Err(io::Error::other("lost editor channel")),
            call = calls.recv() => match call { Some(call) => call, None => return Ok(()) },
        };
        let reply = match operation {
            Operation::Read => Ok(Reply::Draft(draft.clone())),
            Operation::Write(update) if update.revision != draft.revision => {
                Err("stale editor revision".to_owned())
            }
            Operation::Write(update) => validate(&update.content)
                .map_err(|err| err.to_string())
                .map(|()| {
                    draft.content = update.content;
                    draft.revision += 1;
                    Reply::Done
                }),
            Operation::Close { action } => {
                let decision = match action {
                    EditorAction::Abort => Finish::Abort,
                    EditorAction::Save => Finish::Save(draft.content.clone()),
                };
                let result = timeout(HANDSHAKE, async {
                    send(&mut stream, &decision).await?;
                    receive::<Result<(), String>>(&mut stream).await
                })
                .await??;
                match result {
                    Err(err) => Err(err),
                    Ok(()) => {
                        state.send_replace(None);
                        send(&mut stream, &()).await?;
                        let _ = done.send(Ok(Reply::Done));
                        return Ok(());
                    }
                }
            }
        };
        let _ = done.send(reply);
    }
}
