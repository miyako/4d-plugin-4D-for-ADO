//! Shared helpers for the end-to-end tests.

use dbgateway::{Config, ServerHandle};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

pub use dbgw_client::api;

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Process number used for per-process errors; tests run in threads, so each
/// test uses its own number.
pub fn proc_id() -> i32 {
    (COUNTER.fetch_add(1, Ordering::SeqCst) + 1000) as i32
}

pub fn scratch_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("dbgw-tests-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A fresh SQLite database file for one test.
pub fn sqlite_connstr() -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let p = scratch_dir().join(format!("t{}.db", n));
    let _ = std::fs::remove_file(&p);
    format!("Driver=SQLite3;Database={}", p.display())
}

pub fn sqlite_available() -> bool {
    std::env::var("DBGW_SKIP_SQLITE").is_err()
}

/// PostgreSQL Unicode driver connection string, from DBGW_TEST_PG.
pub fn pg_connstr() -> Option<String> {
    std::env::var("DBGW_TEST_PG").ok().filter(|s| !s.is_empty())
}

pub fn config(extra: &str) -> Config {
    let text = format!("[server]\nlisten=[\"127.0.0.1:0\"]\nshutdown_grace_secs=1\n{}", extra);
    Config::parse(&text).expect("test config")
}

pub fn start(extra: &str) -> (ServerHandle, String) {
    let h = dbgateway::start(config(extra)).expect("gateway starts");
    let host = format!("127.0.0.1:{}", h.addrs[0].port());
    (h, host)
}

pub fn start_cfg(cfg: Config) -> (ServerHandle, String) {
    let h = dbgateway::start(cfg).expect("gateway starts");
    let host = format!("127.0.0.1:{}", h.addrs[0].port());
    (h, host)
}

/// Assert that the last error on `conn` has the given code.
#[track_caller]
pub fn assert_err(p: i32, conn: i32, code: i32) {
    let got = api::error_code(p, conn);
    assert_eq!(got, code, "expected error {} got {}: {}", code, got, api::error_string(p, conn));
}

#[track_caller]
pub fn assert_ok(p: i32, conn: i32) {
    assert_err(p, conn, 0);
}
