//! Optional connection pool. Disabled by default.
//!
//! The key contains the backend and the complete native connection string
//! (credentials included), so connections are never shared across different
//! credentials. A connection is returned only after `reset()` succeeds and
//! after all of its cursors were closed.

use crate::backend::Connection;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Pool {
    enabled: bool,
    max_idle_per_key: usize,
    idle: Duration,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    idle: HashMap<String, Vec<(Instant, Box<dyn Connection>)>>,
    hits: u64,
    misses: u64,
    returned: u64,
    discarded: u64,
}

impl Pool {
    pub fn new(enabled: bool, max_idle_per_key: usize, idle_secs: u64) -> Pool {
        Pool {
            enabled,
            max_idle_per_key,
            idle: Duration::from_secs(idle_secs),
            inner: Mutex::new(Inner::default()),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn key(backend: &str, conn_str: &str, login_timeout: Option<u32>) -> String {
        format!("{}\u{0}{}\u{0}{:?}", backend, conn_str, login_timeout)
    }

    pub fn take(&self, key: &str) -> Option<Box<dyn Connection>> {
        if !self.enabled {
            return None;
        }
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let mut expired = 0;
        let mut found = None;
        if let Some(list) = g.idle.get_mut(key) {
            while let Some((t, c)) = list.pop() {
                if now.duration_since(t) <= self.idle {
                    found = Some(c);
                    break;
                }
                expired += 1;
            }
        }
        g.discarded += expired;
        if found.is_some() {
            g.hits += 1;
        } else {
            g.misses += 1;
        }
        found
    }

    pub fn put(&self, key: String, mut conn: Box<dyn Connection>) {
        if !self.enabled {
            return;
        }
        if conn.reset().is_err() {
            self.inner.lock().unwrap_or_else(|p| p.into_inner()).discarded += 1;
            return;
        }
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let list = g.idle.entry(key).or_default();
        if list.len() >= self.max_idle_per_key {
            drop(conn);
            g.discarded += 1;
            return;
        }
        list.push((Instant::now(), conn));
        g.returned += 1;
    }

    pub fn clear(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        g.idle.clear();
    }

    pub fn stats(&self) -> serde_json::Value {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        serde_json::json!({
            "enabled": self.enabled,
            "idle_connections": g.idle.values().map(|v| v.len()).sum::<usize>(),
            "keys": g.idle.len(),
            "hits": g.hits,
            "misses": g.misses,
            "returned": g.returned,
            "discarded": g.discarded,
        })
    }
}
