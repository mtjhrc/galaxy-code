//! Start one local server per private runtime directory. The lock serializes
//! startup only. The server outlives every frontend and owns its socket.
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

pub fn local_server() -> Result<PathBuf> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(runtime) if runtime.is_absolute() => runtime.join("glxy"),
        _ => std::env::temp_dir().join(format!("glxy-{uid}")),
    };
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0,
        "expected private runtime directory at {}",
        dir.display()
    );
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join("launch.lock"))?;
    lock.lock()?;
    let socket = dir.join("session.sock");
    match UnixStream::connect(&socket) {
        Ok(_) => return Ok(socket),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            ensure!(
                socket.symlink_metadata()?.file_type().is_socket(),
                "unexpected file at {}",
                socket.display()
            );
            std::fs::remove_file(&socket)?;
        }
        Err(e) => return Err(e.into()),
    }
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("session")
        .arg("--socket")
        .arg(&socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and the child has no other threads.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().context("starting Galaxy session server")?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            bail!(
                "session server exited with {status}. Run glxy session --socket {} to inspect startup errors",
                socket.display()
            );
        }
        if socket.try_exists()? {
            std::thread::spawn(move || {
                if let Err(err) = child.wait() {
                    eprintln!("failed to reap session server: {err}");
                }
            });
            return Ok(socket);
        }
        if start.elapsed() > Duration::from_secs(30) {
            child.kill()?;
            child.wait()?;
            bail!("session server startup timed out");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
