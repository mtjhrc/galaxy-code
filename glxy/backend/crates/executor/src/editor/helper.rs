use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Read;
use std::io::Seek;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::path::PathBuf;

use tokio::net::UnixStream;

use super::Finish;
use super::HELPER;
use super::MAX_TEXT;
use super::Open;
use super::SOCKET;
use super::receive;
use super::send;
use super::validate;

/// Dispatch the editor symlink before the ordinary CLI parses its arguments.
pub fn run_editor_if_requested() -> Option<io::Result<()>> {
    let mut args = std::env::args_os();
    let exe = PathBuf::from(args.next()?);
    if exe.file_name()? != HELPER {
        return None;
    }
    Some((|| {
        let Some(file) = args.next().filter(|_| args.next().is_none()) else {
            return Err(io::Error::other("expected exactly one editor file"));
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(edit(
                &exe.with_file_name(SOCKET),
                std::path::absolute(file)?,
            ))
    })())
}

fn read_text(file: &mut File) -> io::Result<String> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("editor requires a regular file"));
    }
    let mut text = String::new();
    file.take(MAX_TEXT as u64 + 1).read_to_string(&mut text)?;
    validate(&text)?;
    Ok(text)
}

async fn edit(socket: &Path, original: PathBuf) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let mut source = options.open(&original)?;
    let content = read_text(&mut source)?;
    let before = source.metadata()?;
    let open = Open { original, content };
    let mut stream = UnixStream::connect(socket).await?;
    send(&mut stream, &open).await?;
    loop {
        let decision: Finish = receive(&mut stream).await?;
        let outcome = match &decision {
            Finish::Abort => Ok(()),
            Finish::Save(text) => (|| -> io::Result<()> {
                validate(text)?;
                let changed = *text != open.content;
                let mut file = options.write(changed).open(&open.original)?;
                let current = file.metadata()?;
                if current.dev() != before.dev()
                    || current.ino() != before.ino()
                    || read_text(&mut file)? != open.content
                {
                    return Err(io::Error::other("editor target changed while editing"));
                }
                if changed {
                    file.rewind()?;
                    file.write_all(text.as_bytes())?;
                    file.set_len(text.len() as u64)?;
                }
                Ok(())
            })(),
        };
        let success = outcome.is_ok();
        send(&mut stream, &outcome.map_err(|err| err.to_string())).await?;
        if success {
            // Wait until the executor has invalidated the reference.
            receive::<()>(&mut stream).await?;
            return match decision {
                Finish::Abort => Err(io::Error::other("editor aborted")),
                Finish::Save(_) => Ok(()),
            };
        }
    }
}
