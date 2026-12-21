//! Gateway configuration (TOML). See docs/administrator-guide.md.

use serde::Deserialize;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub server: Server,
    pub tls: Tls,
    pub auth: Auth,
    pub limits: Limits,
    pub odbc: Odbc,
    pub pool: Pool,
    pub log: Log,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            server: Server::default(),
            tls: Tls::default(),
            auth: Auth::default(),
            limits: Limits::default(),
            odbc: Odbc::default(),
            pool: Pool::default(),
            log: Log::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Server {
    /// Addresses to listen on. Default: loopback only.
    pub listen: Vec<String>,
    pub max_clients: usize,
    pub max_connections_per_session: usize,
    pub max_cursors_per_connection: usize,
    pub idle_timeout_secs: u64,
    pub handshake_timeout_secs: u64,
    pub shutdown_grace_secs: u64,
}

impl Default for Server {
    fn default() -> Self {
        Server {
            listen: vec![format!("127.0.0.1:{}", dbgw_protocol::DEFAULT_PORT)],
            max_clients: 64,
            max_connections_per_session: 16,
            max_cursors_per_connection: 32,
            idle_timeout_secs: 1800,
            handshake_timeout_secs: 10,
            shutdown_grace_secs: 10,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Tls {
    /// PEM certificate chain. TLS is enabled when both cert and key are set.
    pub cert: Option<String>,
    /// PEM private key.
    pub key: Option<String>,
    /// PEM CA bundle; when set, clients must present a certificate it signed (mutual TLS).
    pub client_ca: Option<String>,
    /// "1.2" (default) or "1.3".
    pub min_version: Option<String>,
}

impl Tls {
    pub fn enabled(&self) -> bool {
        self.cert.is_some() && self.key.is_some()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Auth {
    /// "none" or "token".
    pub mode: String,
    /// SHA-256 (hex) of accepted tokens. Generate with `dbgateway hash-token`.
    pub token_sha256: Vec<String>,
    pub failure_delay_ms: u64,
}

impl Default for Auth {
    fn default() -> Self {
        Auth { mode: "none".into(), token_sha256: vec![], failure_delay_ms: 500 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub max_json_bytes: usize,
    pub max_blob_bytes: usize,
    pub max_cell_bytes: usize,
    pub max_fetch_bytes: usize,
    pub max_fetch_rows: u32,
    pub max_buffered_bytes: usize,
    pub default_inline_max: u64,
    /// Default statement timeout when the client sets none. 0 = driver default.
    pub query_timeout_secs: u32,
    pub login_timeout_secs: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_json_bytes: 16 << 20,
            max_blob_bytes: 256 << 20,
            max_cell_bytes: 256 << 20,
            max_fetch_bytes: 8 << 20,
            max_fetch_rows: 1000,
            max_buffered_bytes: 256 << 20,
            default_inline_max: 1 << 20,
            query_timeout_secs: 0,
            login_timeout_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Odbc {
    pub enabled: bool,
    /// Path of the driver manager library; empty = platform default search.
    pub driver_manager: Option<String>,
}

impl Default for Odbc {
    fn default() -> Self {
        Odbc { enabled: true, driver_manager: None }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Pool {
    pub enabled: bool,
    pub max_idle_per_key: usize,
    pub idle_secs: u64,
}

impl Default for Pool {
    fn default() -> Self {
        Pool { enabled: false, max_idle_per_key: 4, idle_secs: 300 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Log {
    /// error, warn, info, debug
    pub level: String,
    /// Log file; empty = standard error.
    pub file: Option<String>,
    /// Log SQL text (never parameter values). Off by default.
    pub log_sql: bool,
    /// Rotate the log file at this size, keeping one previous generation
    /// (`<file>.1`). 0 disables rotation. Default: 16 MiB.
    pub max_bytes: u64,
}

pub const DEFAULT_LOG_MAX_BYTES: u64 = 16 * 1024 * 1024;

impl Default for Log {
    fn default() -> Self {
        Log {
            level: "info".into(),
            file: None,
            log_sql: false,
            max_bytes: DEFAULT_LOG_MAX_BYTES,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config = toml::from_str(text).map_err(|e| format!("invalid configuration: {}", e))?;
        c.validate()?;
        Ok(c)
    }

    pub fn listen_addrs(&self) -> Result<Vec<SocketAddr>, String> {
        let mut v = Vec::new();
        for l in &self.server.listen {
            let addrs: Vec<SocketAddr> = l
                .to_socket_addrs()
                .map_err(|e| format!("invalid listen address '{}': {}", l, e))?
                .collect();
            if addrs.is_empty() {
                return Err(format!("listen address '{}' resolves to nothing", l));
            }
            v.extend(addrs);
        }
        Ok(v)
    }

    pub fn is_remote(&self) -> Result<bool, String> {
        Ok(self.listen_addrs()?.iter().any(|a| !a.ip().is_loopback()))
    }

    /// Security policy: a non-loopback listener requires TLS and authentication.
    pub fn validate(&self) -> Result<(), String> {
        if self.server.listen.is_empty() {
            return Err("server.listen must contain at least one address".into());
        }
        let remote = self.is_remote()?;
        match self.auth.mode.as_str() {
            "none" => {}
            "token" => {
                if self.auth.token_sha256.is_empty() {
                    return Err("auth.mode = \"token\" requires at least one auth.token_sha256 entry".into());
                }
                for h in &self.auth.token_sha256 {
                    if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("auth.token_sha256 entries must be 64 hexadecimal characters".into());
                    }
                }
            }
            m => return Err(format!("unknown auth.mode '{}' (expected none or token)", m)),
        }
        if self.tls.cert.is_some() != self.tls.key.is_some() {
            return Err("tls.cert and tls.key must be set together".into());
        }
        if let Some(v) = &self.tls.min_version {
            if v != "1.2" && v != "1.3" {
                return Err("tls.min_version must be \"1.2\" or \"1.3\"".into());
            }
        }
        if self.tls.client_ca.is_some() && !self.tls.enabled() {
            return Err("tls.client_ca requires tls.cert and tls.key".into());
        }
        if remote {
            if !self.tls.enabled() {
                return Err("a non-loopback listen address requires TLS (tls.cert and tls.key)".into());
            }
            if self.auth.mode != "token" {
                return Err("a non-loopback listen address requires auth.mode = \"token\"".into());
            }
        }
        if self.server.max_clients == 0 {
            return Err("server.max_clients must be at least 1".into());
        }
        if !["error", "warn", "info", "debug"].contains(&self.log.level.as_str()) {
            return Err("log.level must be error, warn, info or debug".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_rotates_by_default() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.log.max_bytes, DEFAULT_LOG_MAX_BYTES);
        let c = Config::parse("[log]\nmax_bytes = 1024").unwrap();
        assert_eq!(c.log.max_bytes, 1024);
        let c = Config::parse("[log]\nmax_bytes = 0").unwrap();
        assert_eq!(c.log.max_bytes, 0);
    }

    #[test]
    fn default_is_loopback_and_valid() {
        let c = Config::parse("").unwrap();
        assert!(!c.is_remote().unwrap());
        assert_eq!(c.auth.mode, "none");
    }

    #[test]
    fn remote_requires_tls_and_auth() {
        let e = Config::parse("[server]\nlisten=[\"0.0.0.0:19790\"]").unwrap_err();
        assert!(e.contains("TLS"), "{}", e);
        let e = Config::parse("[server]\nlisten=[\"0.0.0.0:19790\"]\n[tls]\ncert=\"a\"\nkey=\"b\"").unwrap_err();
        assert!(e.contains("token"), "{}", e);
        let ok = format!(
            "[server]\nlisten=[\"0.0.0.0:19790\"]\n[tls]\ncert=\"a\"\nkey=\"b\"\n[auth]\nmode=\"token\"\ntoken_sha256=[\"{}\"]",
            "a".repeat(64)
        );
        Config::parse(&ok).unwrap();
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(Config::parse("[server]\nlistn=[]").is_err());
        assert!(Config::parse("[auth]\nmode=\"password\"").is_err());
    }
}
