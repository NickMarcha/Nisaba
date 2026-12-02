//! The desktop setup: a remote server R, and two local servers A and B in
//! vault mode, each with its own folder and R as its upstream. A TCP proxy
//! sits between each local server and R, so a test can take one device
//! offline and bring it back without stopping anything.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nisaba_server::{Config, RunningServer};

use super::check::Endpoint;
use super::{
    config, eventually, start, tmp, url, vault_config, with_upstream, Client, Proxy, SLOW,
};

pub fn local_config(data: &Path, vault: &Path, upstream: &Proxy) -> Config {
    with_upstream(vault_config(data, vault), &upstream.url())
}

pub fn sql(db: &PathBuf, q: &str) -> i64 {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row(q, [], |r| r.get(0)).unwrap()
}

pub struct Net {
    pub dr: tempfile::TempDir,
    pub da: tempfile::TempDir,
    pub db: tempfile::TempDir,
    pub va: tempfile::TempDir,
    pub vb: tempfile::TempDir,
    pub r: RunningServer,
    pub a: Option<RunningServer>,
    pub b: Option<RunningServer>,
    pub pa: Proxy,
    pub pb: Proxy,
}

impl Net {
    pub async fn start() -> Net {
        Net::start_with(|_| {}).await
    }

    /// `prepare` runs on A's vault folder before A starts.
    pub async fn start_with(prepare: impl FnOnce(&Path)) -> Net {
        let (dr, da, db, va, vb) = (tmp(), tmp(), tmp(), tmp(), tmp());
        let r = start(config(dr.path())).await;
        let pa = Proxy::start(r.addr).await;
        let pb = Proxy::start(r.addr).await;
        prepare(va.path());
        let a = start(local_config(da.path(), va.path(), &pa)).await;
        let b = start(local_config(db.path(), vb.path(), &pb)).await;
        let net = Net {
            dr,
            da,
            db,
            va,
            vb,
            r,
            a: Some(a),
            b: Some(b),
            pa,
            pb,
        };
        eventually("A and B connected", || {
            net.a().upstream().unwrap().connected() && net.b().upstream().unwrap().connected()
        })
        .await;
        net
    }

    pub fn a(&self) -> &RunningServer {
        self.a.as_ref().unwrap()
    }

    pub fn b(&self) -> &RunningServer {
        self.b.as_ref().unwrap()
    }

    pub fn va(&self) -> &Path {
        self.va.path()
    }

    pub fn vb(&self) -> &Path {
        self.vb.path()
    }

    pub async fn restart_a(&mut self) {
        self.a.take().unwrap().shutdown().await;
        self.a = Some(start(local_config(self.da.path(), self.va.path(), &self.pa)).await);
    }

    /// Cut both devices off from R and wait until both links notice.
    pub async fn both_offline(&self) {
        self.pa.cut();
        self.pb.cut();
        eventually("both offline", || {
            !self.a().upstream().unwrap().connected() && !self.b().upstream().unwrap().connected()
        })
        .await;
    }

    pub async fn a_offline(&self) {
        self.pa.cut();
        eventually("A offline", || !self.a().upstream().unwrap().connected()).await;
    }

    pub async fn b_offline(&self) {
        self.pb.cut();
        eventually("B offline", || !self.b().upstream().unwrap().connected()).await;
    }

    pub async fn flush(&self) {
        self.a().flush_vault().await;
        self.b().flush_vault().await;
    }

    /// A fresh client of R.
    pub async fn observer(&self) -> Client {
        let mut c = Client::new("observer", &url(&self.r));
        c.connect().await.unwrap();
        c
    }

    /// R, A and B for [`super::check::converge`].
    pub fn endpoints(&self) -> Vec<Endpoint<'_>> {
        vec![
            Endpoint {
                name: "R".into(),
                url: url(&self.r),
                server: Some(&self.r),
                vault: None,
                markdown: Some(super::md_root(self.dr.path())),
            },
            Endpoint {
                name: "A".into(),
                url: url(self.a()),
                server: Some(self.a()),
                vault: Some(self.va().to_path_buf()),
                markdown: None,
            },
            Endpoint {
                name: "B".into(),
                url: url(self.b()),
                server: Some(self.b()),
                vault: Some(self.vb().to_path_buf()),
                markdown: None,
            },
        ]
    }

    pub async fn shutdown(mut self) {
        if let Some(a) = self.a.take() {
            a.shutdown().await;
        }
        if let Some(b) = self.b.take() {
            b.shutdown().await;
        }
        self.r.shutdown().await;
    }
}

/// Highest seq R has handed out: grows with every update R stores.
pub fn r_head(net: &Net) -> i64 {
    sql(
        &super::db_file(net.dr.path()),
        "SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'updates'), 0)",
    )
}

/// R's update count stays the same for a while: nothing is bouncing
/// between the servers.
pub async fn assert_quiet(net: &Net) {
    net.flush().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = r_head(net);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    net.flush().await;
    let after = r_head(net);
    println!("R head seq over 1.5 s: {before} -> {after}");
    assert_eq!(before, after, "updates keep arriving at R: an echo loop");
}

/// Wait until `s` has exactly `n` docs waiting to go upstream.
pub async fn wait_pending(s: &RunningServer, n: usize) {
    let deadline = Instant::now() + SLOW;
    loop {
        let p = s.upstream().unwrap().pending().await;
        if p == n {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "pending stayed at {p}, wanted {n}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Wait until a local edit is imported and waits to go upstream.
pub async fn wait_some_pending(s: &RunningServer) -> usize {
    let deadline = Instant::now() + SLOW;
    loop {
        let p = s.upstream().unwrap().pending().await;
        if p > 0 {
            return p;
        }
        assert!(Instant::now() < deadline, "nothing became pending");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
