//! Pinned MockServer provisioning, its process, and a per-test async client.
//!
//! The suite runs one MockServer for the whole run. Each test gets a URL
//! prefix of its own, so expectations and recorded requests never mix.

use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use mockserver_client::ClientBuilder;
use mockserver_client::HttpRequest;
use mockserver_client::MockServerClient;
use mockserver_client::launcher::sha256_file;
use serde_json::Value;
use serde_json::json;
use tokio::io::AsyncWriteExt;

use crate::process::die_with_parent;

pub const VERSION: &str = "9.4.1";

/// SHA-256 digests of the self-contained release bundles. Update them together
/// with [`VERSION`] from the release's asset digests.
const BUNDLES: &[(&str, &str, &str)] = &[
    (
        "linux",
        "x86_64",
        "265573f4832d542a4f79688c8081c7bac23dc7bcbd638166a154e5526183ec66",
    ),
    (
        "linux",
        "aarch64",
        "2b827c5b36069581f8bca29c3f409bd6211aad532a28784d631db6ea5b479114",
    ),
    (
        "macos",
        "x86_64",
        "6a10326711017166519c395dc4156854aa02612b8a637d8d5873dbbad8708cac",
    ),
    (
        "macos",
        "aarch64",
        "27701fede99c3e975c138dfe4ea4aabf734181f37881e89399ea2d64ce85ce2b",
    ),
];

const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

/// Returns the extracted bundle, downloading and verifying it on first use.
///
/// `GLXY_E2E_MOCKSERVER_ARCHIVE` may name an already downloaded archive. It
/// is verified against the same pinned digest.
pub async fn install(cache: &Path) -> Result<PathBuf> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let Some((_, _, digest)) = BUNDLES.iter().find(|(o, a, _)| *o == os && *a == arch) else {
        bail!("no pinned MockServer bundle for {os}-{arch}");
    };
    let os_name = if os == "macos" { "darwin" } else { os };
    let name = format!("mockserver-{VERSION}-{os_name}-{arch}");
    let bundle = cache.join(&name);
    let stamp = bundle.join(".sha256");

    tokio::fs::create_dir_all(cache).await?;
    // Serialize concurrent runs sharing the cache.
    let lock = std::fs::File::create(cache.join(".lock"))?;
    let _guard = tokio::task::spawn_blocking(move || lock.lock().map(|()| lock)).await??;

    if tokio::fs::read_to_string(&stamp).await.ok().as_deref() == Some(*digest) {
        return Ok(bundle);
    }

    let provided = std::env::var_os("GLXY_E2E_MOCKSERVER_ARCHIVE").map(PathBuf::from);
    let archive = match &provided {
        Some(path) => path.clone(),
        None => {
            let archive = cache.join(format!("{name}.tar.gz"));
            let url = format!(
                "https://github.com/mock-server/mockserver-monorepo/releases/download/mockserver-{VERSION}/{name}.tar.gz"
            );
            eprintln!("downloading {url}");
            download(&url, &archive).await?;
            archive
        }
    };
    let actual = {
        let archive = archive.clone();
        tokio::task::spawn_blocking(move || sha256_file(&archive)).await??
    };
    if actual != *digest {
        if provided.is_none() {
            tokio::fs::remove_file(&archive).await?;
        }
        bail!(
            "{} has SHA-256 {actual}, expected {digest}",
            archive.display()
        );
    }

    if tokio::fs::try_exists(&bundle).await? {
        tokio::fs::remove_dir_all(&bundle).await?;
    }
    let status = tokio::process::Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(cache)
        .status()
        .await
        .context("running tar")?;
    if !status.success() {
        bail!("tar failed to extract {}: {status}", archive.display());
    }
    tokio::fs::write(&stamp, digest).await?;
    if provided.is_none() {
        tokio::fs::remove_file(&archive).await?;
    }
    Ok(bundle)
}

async fn download(url: &str, dest: &Path) -> Result<()> {
    let partial = dest.with_extension("part");
    let mut response = reqwest::get(url).await?.error_for_status()?;
    let mut file = tokio::fs::File::create(&partial).await?;
    while let Some(chunk) = response.chunk().await? {
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    tokio::fs::rename(&partial, dest).await?;
    Ok(())
}

/// A running MockServer, killed when dropped.
pub struct MockServer {
    child: Child,
    port: u16,
    client: Arc<MockServerClient>,
}

impl MockServer {
    /// Starts the bundled server on an ephemeral port in `dir`, a scratch
    /// directory for its log and the CA certificate it writes on startup.
    /// Tests use plain HTTP, so the certificate is never used.
    ///
    /// Call this from a thread that outlives the run: on Linux the server is
    /// killed when the spawning thread exits.
    pub fn start(bundle: &Path, dir: &Path) -> Result<Self> {
        let log = dir.join("mockserver.log");
        let mut command = Command::new(bundle.join("runtime/bin/java"));
        command
            .args([
                "-XX:-UseBASE64Intrinsics",
                "-XX:+UseSerialGC",
                "-XX:TieredStopAtLevel=1",
                // Answer unmatched requests with 404 instead of forwarding them
                // to the host they name.
                "-Dmockserver.attemptToProxyIfNoMatchingExpectation=false",
                "-jar",
            ])
            .arg(bundle.join("lib/mockserver.jar"))
            .args(["-serverPort", "0", "-logLevel", "INFO"])
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        die_with_parent(&mut command);
        let mut child = command.spawn().context("starting MockServer")?;

        let (tx, rx) = mpsc::channel();
        let mut log_file = std::fs::File::create(&log)?;
        let stdout = child.stdout.take().context("MockServer stdout")?;
        let stderr = child.stderr.take().context("MockServer stderr")?;
        let mut stderr_log = log_file.try_clone()?;
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = writeln!(stderr_log, "{line}");
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some((_, port)) = line.split_once("started on port: ") {
                    let _ = tx.send(port.trim().parse::<u16>());
                }
                let _ = writeln!(log_file, "{line}");
            }
        });

        let port = match rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(port)) => port,
            Ok(Err(err)) => {
                let _ = child.kill();
                bail!(
                    "MockServer reported an invalid port ({err}); see {}",
                    log.display()
                );
            }
            Err(err) => {
                let _ = child.kill();
                bail!(
                    "MockServer did not report its port ({err}); see {}",
                    log.display()
                );
            }
        };
        let client = ClientBuilder::new("127.0.0.1", port).build()?;
        Ok(Self {
            child,
            port,
            client: Arc::new(client),
        })
    }

    /// A client whose expectations and queries are confined to `prefix`.
    pub fn scoped(&self, prefix: &str) -> Mock {
        Mock {
            client: Arc::clone(&self.client),
            base_url: format!("http://127.0.0.1:{}{prefix}", self.port),
            prefix: prefix.to_string(),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One test's view of the shared MockServer.
///
/// The upstream client is blocking, so every call runs on Tokio's blocking pool.
#[derive(Clone)]
pub struct Mock {
    client: Arc<MockServerClient>,
    base_url: String,
    prefix: String,
}

impl Mock {
    /// The base URL that providers should use as their host.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// The URL path for `path` under this test's prefix.
    pub fn path(&self, path: &str) -> String {
        format!("{}/{}", self.prefix, path.trim_start_matches('/'))
    }

    async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&MockServerClient) -> mockserver_client::Result<T> + Send + 'static,
    ) -> Result<T> {
        let client = Arc::clone(&self.client);
        Ok(tokio::task::spawn_blocking(move || f(&client)).await??)
    }

    /// Registers raw expectation JSON, as produced by the upstream builders.
    pub async fn upsert(&self, expectations: Vec<Value>) -> Result<()> {
        self.call(move |c| c.upsert_raw(Value::Array(expectations)))
            .await
            .map(drop)
    }

    /// Answers `GET path` with `body` as JSON, for as long as the test runs.
    pub async fn get_json(&self, path: &str, body: &Value) -> Result<()> {
        self.upsert(vec![json!({
            "httpRequest": { "method": "GET", "path": self.path(path) },
            "httpResponse": {
                "statusCode": 200,
                "headers": { "content-type": ["application/json"] },
                "body": body.to_string(),
            },
        })])
        .await
    }

    /// Requests received under this test's prefix, oldest first.
    pub async fn requests(&self) -> Result<Vec<HttpRequest>> {
        let filter = HttpRequest::new().path(format!("{}/.*", self.prefix));
        self.call(move |c| c.retrieve_recorded_requests(Some(&filter)))
            .await
    }

    /// Removes this test's expectations and recorded requests.
    pub async fn clear(&self) -> Result<()> {
        let filter = HttpRequest::new().path(format!("{}/.*", self.prefix));
        self.call(move |c| c.clear(Some(&filter), None)).await
    }
}
