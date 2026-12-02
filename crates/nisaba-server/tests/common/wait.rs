//! Waiting with a deadline instead of fixed sleeps.

use std::time::{Duration, Instant};

use super::Client;

/// How long a test waits for something before it fails. Convergence across
/// three servers takes a few hops, and CI machines are slow.
pub const SLOW: Duration = Duration::from_secs(60);

/// Poll `cond` until it holds. Panics with `what` after [`SLOW`].
pub async fn eventually(what: &str, cond: impl Fn() -> bool) {
    eventually_for(SLOW, what, cond).await
}

pub async fn eventually_for(limit: Duration, what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + limit;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Keep the client's socket served while waiting for `cond`. Works for an
/// offline client too, which then only waits.
pub async fn until(c: &mut Client, what: &str, cond: impl Fn(&Client) -> bool) {
    let deadline = Instant::now() + SLOW;
    while !cond(c) {
        assert!(
            Instant::now() < deadline,
            "{}: timed out waiting for: {what}",
            c.name
        );
        if c.online() {
            c.pump_for(Duration::from_millis(25)).await;
        } else {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

/// Serve several clients for a moment, so none of their sockets backs up.
pub async fn pump_all(clients: &mut [&mut Client], each: Duration) {
    for c in clients.iter_mut() {
        if c.online() {
            c.pump_for(each).await;
        }
    }
}
