//! Binary file and command endpoints. The server pumps bytes between two
//! independent executors and finishes the producer before publishing the sink.
use std::io::Error;
use std::io::Result;
use std::path::PathBuf;
use std::process::Stdio;

use galaxy_code_executor_protocol::relay::CHUNK_SIZE;
use galaxy_code_executor_protocol::relay::Relay;
use galaxy_code_executor_protocol::relay::Reply;
use galaxy_code_executor_protocol::relay::TransferEndpoint;
use galaxy_code_utils_pty::process_group::kill_process_group;
use tempfile::TempPath;
use tokio::io::AsyncRead;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWrite;
use tokio::io::AsyncWriteExt;
use tokio::process::Child;
use tokio::process::Command;
use tokio::task::JoinHandle;

pub(super) struct Endpoint {
    reader: Option<Box<dyn AsyncRead + Unpin + Send>>,
    writer: Option<Box<dyn AsyncWrite + Unpin + Send>>,
    staged: Option<(TempPath, PathBuf, bool)>,
    child: Option<Child>,
    stdout: Option<JoinHandle<Result<(String, bool)>>>,
    stderr: Option<JoinHandle<Result<(String, bool)>>>,
}

// Drain diagnostic pipes even after reaching the reporting limit, or the
// subprocess can block waiting for its stderr/stdout buffer to empty.
async fn collect(mut pipe: impl AsyncRead + Unpin) -> Result<(String, bool)> {
    let mut output = Vec::new();
    let mut buf = [0; 8192];
    let mut truncated = false;
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let keep = n.min(buf.len() - output.len());
        truncated |= keep < n;
        output.extend_from_slice(&buf[..keep]);
    }
    Ok((String::from_utf8_lossy(&output).into_owned(), truncated))
}

impl Endpoint {
    pub(super) async fn open(endpoint: TransferEndpoint) -> Result<Self> {
        let mut stream = Self {
            reader: None,
            writer: None,
            staged: None,
            child: None,
            stdout: None,
            stderr: None,
        };
        let producer = matches!(endpoint, TransferEndpoint::Produce { .. });
        match endpoint {
            TransferEndpoint::ReadFile { path } => {
                if !path.is_absolute() {
                    return Err(Error::other("expected absolute source path"));
                }
                let file = tokio::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(path)
                    .await?;
                if !file.metadata().await?.is_file() {
                    return Err(Error::other("expected a regular file"));
                }
                stream.reader = Some(Box::new(file));
            }
            TransferEndpoint::WriteFile { path, overwrite } => {
                if !path.is_absolute() {
                    return Err(Error::other("expected absolute destination path"));
                }
                if !overwrite && tokio::fs::try_exists(&path).await? {
                    return Err(Error::other("destination already exists"));
                }
                let parent = path
                    .parent()
                    .ok_or_else(|| Error::other("missing parent directory"))?
                    .to_owned();
                let (file, temp) =
                    tokio::task::spawn_blocking(move || tempfile::NamedTempFile::new_in(parent))
                        .await??
                        .into_parts();
                stream.writer = Some(Box::new(tokio::fs::File::from_std(file)));
                stream.staged = Some((temp, path, overwrite));
            }
            TransferEndpoint::Produce { cwd, command }
            | TransferEndpoint::Consume { cwd, command } => {
                if !cwd.is_absolute() {
                    return Err(Error::other("expected absolute working directory"));
                }
                let mut child = Command::new("/bin/bash")
                    .args(["-o", "pipefail", "-c", &command])
                    .current_dir(cwd)
                    .process_group(0)
                    .kill_on_drop(true)
                    .stdin(if producer {
                        Stdio::null()
                    } else {
                        Stdio::piped()
                    })
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()?;
                let output = child
                    .stdout
                    .take()
                    .ok_or_else(|| Error::other("missing stdout"))?;
                let errors = child
                    .stderr
                    .take()
                    .ok_or_else(|| Error::other("missing stderr"))?;
                stream.stderr = Some(tokio::spawn(collect(errors)));
                if producer {
                    stream.reader = Some(Box::new(output));
                } else {
                    stream.stdout = Some(tokio::spawn(collect(output)));
                    stream.writer = Some(Box::new(
                        child
                            .stdin
                            .take()
                            .ok_or_else(|| Error::other("missing stdin"))?,
                    ));
                }
                stream.child = Some(child);
            }
        }
        Ok(stream)
    }

    pub(super) async fn request(&mut self, op: Relay) -> Result<Reply> {
        match op {
            Relay::Read { .. } => {
                let reader = self
                    .reader
                    .as_mut()
                    .ok_or_else(|| Error::other("not a source"))?;
                let mut data = vec![0; CHUNK_SIZE];
                let count = reader.read(&mut data).await?;
                data.truncate(count);
                Ok(Reply::Data(data.into()))
            }
            Relay::Write { data, .. } => {
                if data.0.len() > CHUNK_SIZE {
                    return Err(Error::other("oversized transfer chunk"));
                }
                let writer = self
                    .writer
                    .as_mut()
                    .ok_or_else(|| Error::other("not a sink"))?;
                writer.write_all(&data.0).await?;
                Ok(Reply::Done)
            }
            Relay::Finish { .. } => {
                if self.reader.is_none() && self.writer.is_none() {
                    return Err(Error::other("transfer already finished"));
                }
                if let Some(mut writer) = self.writer.take() {
                    writer.flush().await?;
                }
                self.reader.take();
                if let Some((temp, path, overwrite)) = self.staged.take() {
                    if overwrite {
                        temp.persist(path)?;
                    } else {
                        temp.persist_noclobber(path)?;
                    }
                }
                if let Some(child) = self.child.as_mut() {
                    let status = child.wait().await?;
                    if !status.success() {
                        let errors = self
                            .stderr
                            .as_mut()
                            .ok_or_else(|| Error::other("missing stderr"))?
                            .await??;
                        return Err(Error::other(format!(
                            "transfer command exited with {status}: {}",
                            errors.0
                        )));
                    }
                }
                let (output, truncated) = match &mut self.stdout {
                    Some(task) => task.await??,
                    None => (String::new(), false),
                };
                Ok(Reply::Finished { output, truncated })
            }
            Relay::Close { .. }
            | Relay::Open { .. }
            | Relay::OpenMcp { .. }
            | Relay::OpenTransfer { .. } => Err(Error::other("invalid transfer operation")),
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some(pid) = self.child.as_ref().and_then(Child::id)
            && let Err(err) = kill_process_group(pid)
        {
            tracing::warn!(%err, "failed to stop transfer command");
        }
        for task in [self.stdout.take(), self.stderr.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[tokio::test]
    async fn publish_is_explicit_and_never_clobbers_a_racing_writer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("target");
        let open = || {
            Endpoint::open(TransferEndpoint::WriteFile {
                path: path.clone(),
                overwrite: false,
            })
        };
        let mut staging = open().await?;
        staging
            .request(Relay::Write {
                id: 1,
                data: vec![0, 255].into(),
            })
            .await?;
        assert!(!path.try_exists()?);
        drop(staging);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        let mut competing = open().await?;
        std::fs::write(&path, b"existing")?;
        assert!(competing.request(Relay::Finish { id: 2 }).await.is_err());
        assert_eq!(std::fs::read(&path)?, b"existing");
        assert!(open().await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn bounded_command_output_and_eof() -> Result<()> {
        let mut endpoint = Endpoint::open(TransferEndpoint::Consume {
            command: "cat >/dev/null; head -c 70000 /dev/zero".into(),
            cwd: std::env::current_dir()?,
        })
        .await?;
        let done = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            endpoint.request(Relay::Finish { id: 1 }),
        )
        .await??;
        let Reply::Finished { output, truncated } = done else {
            return Err(Error::other("expected completion"));
        };
        assert_eq!((output.len(), truncated), (8192, true));
        assert!(endpoint.request(Relay::Finish { id: 1 }).await.is_err());
        Ok(())
    }
}
