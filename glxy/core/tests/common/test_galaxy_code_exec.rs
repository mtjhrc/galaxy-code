#![allow(clippy::expect_used)]
use std::cell::RefCell;
use std::path::Path;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;
use wiremock::MockServer;

pub struct TestCodexExecBuilder {
    home: TempDir,
    cwd: TempDir,
    backend_socket_dir: TempDir,
    backend_process: RefCell<Option<Child>>,
}

impl TestCodexExecBuilder {
    pub fn cmd(&self) -> assert_cmd::Command {
        let socket_path = self.ensure_backend_started(None);
        let mut cmd = assert_cmd::Command::new(
            galaxy_code_utils_cargo_bin::cargo_bin("galaxy-code-exec")
                .expect("should find binary for galaxy-code-exec"),
        );
        cmd.current_dir(self.cwd.path())
            .env("GLXY_HOME", self.home.path())
            .env("OPENAI_API_KEY", "dummy")
            .arg("--glxy-socket")
            .arg(socket_path);
        cmd
    }
    pub fn cmd_with_server(&self, server: &MockServer) -> assert_cmd::Command {
        self.ensure_backend_started(Some(server));
        let mut cmd = self.cmd();
        let base = format!("{}/v1", server.uri());
        cmd.arg("-c")
            .arg(format!("openai_base_url={}", toml_string_literal(&base)));
        cmd
    }

    pub fn cwd_path(&self) -> &Path {
        self.cwd.path()
    }
    pub fn home_path(&self) -> &Path {
        self.home.path()
    }

    fn ensure_backend_started(&self, server: Option<&MockServer>) -> String {
        let socket_path = self.backend_socket_path();
        if self.backend_process.borrow().is_none() {
            if let Some(server) = server {
                self.write_backend_config(server);
            }

            let mut backend = Command::new(
                galaxy_code_utils_cargo_bin::cargo_bin("glxy")
                    .expect("should find binary for glxy"),
            );
            backend
                .current_dir(self.cwd.path())
                .arg("backend")
                .arg("--socket")
                .arg(&socket_path)
                .env("GLXY_HOME", self.home.path())
                .env("OPENAI_API_KEY", "dummy")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = backend.spawn().expect("failed to start glxy backend");
            self.backend_process.replace(Some(child));
            self.wait_for_backend_socket(&socket_path);
        }
        socket_path.to_string_lossy().into_owned()
    }

    fn backend_socket_path(&self) -> std::path::PathBuf {
        self.backend_socket_dir.path().join("glxy-backend.sock")
    }

    fn write_backend_config(&self, server: &MockServer) {
        let config_toml = format!(
            "openai_base_url = {}\n",
            toml_string_literal(&format!("{}/v1", server.uri()))
        );
        std::fs::write(self.home.path().join("config.toml"), config_toml)
            .expect("write backend config");
    }

    fn wait_for_backend_socket(&self, socket_path: &Path) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if socket_path.exists() {
                return;
            }
            if std::time::Instant::now() >= deadline {
                panic!(
                    "timed out waiting for backend socket {}",
                    socket_path.display()
                );
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn toml_string_literal(value: &str) -> String {
    serde_json::to_string(value).expect("serialize TOML string literal")
}

pub fn test_galaxy_code_exec() -> TestCodexExecBuilder {
    TestCodexExecBuilder {
        home: TempDir::new().expect("create temp home"),
        cwd: TempDir::new().expect("create temp cwd"),
        backend_socket_dir: TempDir::new().expect("create temp backend socket dir"),
        backend_process: RefCell::new(None),
    }
}

impl Drop for TestCodexExecBuilder {
    fn drop(&mut self) {
        if let Some(mut child) = self.backend_process.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
