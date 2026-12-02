//! A server on a temp data folder that a test can stop and start again on
//! the same data, in single mode or vault mode, with or without an upstream.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nisaba_server::{Config, RunningServer};

use super::check::Endpoint;
use super::{config, tmp, url, Client, TOKEN};

/// Vault mode on `vault`, with short waits for tests.
pub fn vault_config(data: &Path, vault: &Path) -> Config {
    Config {
        vault_dir: Some(vault.to_path_buf()),
        vault_watch_debounce: Duration::from_millis(30),
        vault_delete_grace: Duration::from_millis(300),
        ..config(data)
    }
}

/// Add an upstream to a config, with short reconnect waits for tests.
pub fn with_upstream(cfg: Config, upstream_url: &str) -> Config {
    Config {
        upstream_url: Some(upstream_url.to_string()),
        upstream_token: Some(TOKEN.into()),
        upstream_backoff_min: Duration::from_millis(50),
        upstream_backoff_max: Duration::from_millis(300),
        ..cfg
    }
}

pub struct TestServer {
    pub data: tempfile::TempDir,
    pub vault: Option<tempfile::TempDir>,
    /// The config the next start uses. After the first start `addr` holds the
    /// port it got, so a restart listens on the same port when it can.
    pub cfg: Config,
    running: Option<RunningServer>,
}

impl TestServer {
    /// Single mode: the Markdown copy is written to `data/main/markdown`.
    pub async fn single() -> TestServer {
        TestServer::with(false, |_| {}).await
    }

    /// Vault mode on a temp folder.
    pub async fn vault() -> TestServer {
        TestServer::with(true, |_| {}).await
    }

    /// `prepare` can change the config before the first start, for example
    /// to add an upstream or write files into the vault folder first.
    pub async fn with(vault: bool, prepare: impl FnOnce(&mut Config)) -> TestServer {
        let data = tmp();
        let v = vault.then(tmp);
        let mut cfg = match &v {
            Some(v) => vault_config(data.path(), v.path()),
            None => config(data.path()),
        };
        prepare(&mut cfg);
        let mut s = TestServer {
            data,
            vault: v,
            cfg,
            running: None,
        };
        s.start().await;
        s
    }

    pub fn server(&self) -> &RunningServer {
        self.running.as_ref().expect("the server is running")
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    pub fn url(&self) -> String {
        url(self.server())
    }

    /// The vault folder, in vault mode.
    pub fn dir(&self) -> &Path {
        self.vault.as_ref().expect("vault mode").path()
    }

    /// The Markdown copy, in single mode.
    pub fn md_root(&self) -> PathBuf {
        super::md_root(self.data.path())
    }

    pub fn db(&self) -> PathBuf {
        super::db_file(self.data.path())
    }

    /// Start on the same data. Tries the previous port for a few seconds,
    /// then takes any free one; clients then need [`TestServer::url`] again.
    pub async fn start(&mut self) {
        assert!(self.running.is_none(), "already running");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match RunningServer::start(self.cfg.clone()).await {
                Ok(s) => {
                    self.cfg.addr = s.addr.to_string();
                    self.running = Some(s);
                    return;
                }
                Err(e) if e.contains("could not listen") => {
                    if Instant::now() > deadline {
                        self.cfg.addr = "127.0.0.1:0".into();
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(e) => panic!("server did not start: {e}"),
            }
        }
    }

    /// Shut down: sockets close with 1012, the database is closed.
    pub async fn stop(&mut self) {
        if let Some(s) = self.running.take() {
            s.shutdown().await;
        }
    }

    pub async fn restart(&mut self) {
        self.stop().await;
        self.start().await;
    }

    /// Write out pending Markdown and vault files, and wait until the
    /// workspace has stored what the bridge sent.
    pub async fn flush(&self) {
        let s = self.server();
        s.flush_vault().await;
        s.flush_markdown().await;
    }

    pub fn client(&self, name: &str) -> Client {
        Client::new(name, &self.url())
    }

    /// A fresh client with everything the server has.
    pub async fn observer(&self) -> Client {
        let mut c = Client::new("observer", &self.url());
        c.connect().await.unwrap();
        c
    }

    /// The vault bridge's update counter: updates it sent to the workspace.
    pub fn bridge_updates(&self) -> u64 {
        self.server().vault().unwrap().stats.updates()
    }

    /// What [`super::check::converge`] checks for this server.
    pub fn endpoint(&self, name: &str) -> Endpoint<'_> {
        Endpoint {
            name: name.to_string(),
            url: self.url(),
            server: Some(self.server()),
            vault: self.vault.as_ref().map(|v| v.path().to_path_buf()),
            markdown: self.vault.is_none().then(|| self.md_root()),
        }
    }

    pub async fn shutdown(mut self) {
        self.stop().await;
    }
}
