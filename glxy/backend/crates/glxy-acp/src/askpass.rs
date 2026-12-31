//! OpenSSH invokes a private symlink to the current binary while bootstrapping.
//! The answer travels on a private Unix stream and the helper's stdout only.
use std::io::Read;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;

pub fn run_if_requested() -> Option<anyhow::Result<()>> {
    let path = std::env::args_os().next()?;
    let path = Path::new(&path);
    if path.file_name()? != "glxy-askpass" {
        return None;
    }
    Some((|| {
        let prompt = std::env::args()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("missing SSH prompt"))?;
        let mut stream = UnixStream::connect(path.with_file_name("prompt.sock"))?;
        stream.write_all(prompt.as_bytes())?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut answer = String::new();
        stream.take(65536).read_to_string(&mut answer)?;
        anyhow::ensure!(answer.ends_with('\n'), "SSH prompt cancelled");
        std::io::stdout().write_all(answer.as_bytes())?;
        Ok(())
    })())
}
