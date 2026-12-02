//! The server binary as a child process, so a test can kill it without a
//! clean shutdown, the way a crash or a power cut stops it.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::check::Endpoint;
use super::TOKEN;

pub struct ProcServer {
    pub addr: SocketAddr,
    pub data: PathBuf,
    pub vault: Option<PathBuf>,
    log: PathBuf,
    child: Option<Child>,
}

fn free_port() -> SocketAddr {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap()
}

impl ProcServer {
    /// Start `nisaba-server` on a free port. The log goes to `server.log`
    /// next to the data folder's workspaces.
    pub async fn spawn(data: &Path, vault: Option<&Path>) -> ProcServer {
        let mut s = ProcServer {
            addr: free_port(),
            data: data.to_path_buf(),
            vault: vault.map(Path::to_path_buf),
            log: data.join("server.log"),
            child: None,
        };
        s.start().await;
        s
    }

    pub fn url(&self) -> String {
        format!("ws://{}/sync", self.addr)
    }

    /// What [`super::check::converge`] checks for this server.
    pub fn endpoint(&self, name: &str) -> Endpoint<'static> {
        Endpoint {
            name: name.to_string(),
            url: self.url(),
            server: None,
            vault: self.vault.clone(),
            markdown: self.vault.is_none().then(|| super::md_root(&self.data)),
        }
    }

    /// Start again on the same data and port, and wait until `/healthz` answers.
    pub async fn start(&mut self) {
        assert!(self.child.is_none(), "already running");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.log)
                .unwrap();
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_nisaba-server"));
            cmd.env("NISABA_ADDR", self.addr.to_string())
                .env("NISABA_DATA_DIR", &self.data)
                .env("NISABA_TOKEN", TOKEN)
                .env("NISABA_MARKDOWN_DEBOUNCE_MS", "20")
                .env("RUST_LOG", "warn")
                .env_remove("NISABA_UPSTREAM_URL")
                .stdin(Stdio::null())
                .stdout(log.try_clone().unwrap())
                .stderr(log);
            match &self.vault {
                Some(v) => cmd.env("NISABA_VAULT_DIR", v),
                None => cmd.env_remove("NISABA_VAULT_DIR"),
            };
            let mut child = cmd.spawn().expect("the server binary starts");
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    // The port may still be held by the old process for a moment.
                    assert!(
                        Instant::now() < deadline,
                        "server exited with {status}; log:\n{}",
                        self.log()
                    );
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    break;
                }
                if healthy(self.addr).await {
                    self.child = Some(child);
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "server not healthy; log:\n{}",
                    self.log()
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
    }

    /// Kill the process with no chance to clean up, and wait until it is gone.
    pub fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for ProcServer {
    fn drop(&mut self) {
        self.kill();
    }
}

async fn healthy(addr: SocketAddr) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(mut s) = tokio::net::TcpStream::connect(addr).await else {
        return false;
    };
    if s.write_all(b"GET /healthz HTTP/1.0\r\nHost: x\r\n\r\n")
        .await
        .is_err()
    {
        return false;
    }
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), s.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).contains(" 200 ")
}
