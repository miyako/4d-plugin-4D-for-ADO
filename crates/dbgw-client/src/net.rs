//! Transport: endpoint parsing, TCP/TLS, request/response with timeouts.

use dbgw_protocol::frame::{read_message, write_message, FrameLimits, Message};
use dbgw_protocol::messages::{Hello, HelloResult, Request, Response};
use dbgw_protocol::{ErrorCode, WireError, DEFAULT_PORT, PROTOCOL_MAJOR, PROTOCOL_MINOR};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    Auto,
    Require,
    Disable,
}

#[derive(Debug, Clone)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
}

fn cfg_err(m: impl Into<String>) -> WireError {
    WireError::new(ErrorCode::Config, m)
}

/// Parse the legacy `host` argument.
///
/// Accepted forms: empty (local gateway, 127.0.0.1), `name`, `name:port`,
/// `[ipv6]:port`, `ipv6`, optionally prefixed by `tls://` (TLS required) or
/// `tcp://` (plaintext; loopback only).
pub fn parse_host(host: &str) -> Result<Endpoint, WireError> {
    let h = host.trim();
    let (tls, rest) = if let Some(r) = strip_ci(h, "tls://") {
        (TlsMode::Require, r)
    } else if let Some(r) = strip_ci(h, "tcp://") {
        (TlsMode::Disable, r)
    } else {
        (TlsMode::Auto, h)
    };
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() {
        return Ok(Endpoint { host: "127.0.0.1".into(), port: DEFAULT_PORT, tls });
    }
    let (name, port) = if let Some(r) = rest.strip_prefix('[') {
        let end = r.find(']').ok_or_else(|| cfg_err(format!("invalid host '{}'", host)))?;
        let name = &r[..end];
        let after = &r[end + 1..];
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse().map_err(|_| cfg_err(format!("invalid port in '{}'", host)))?,
            None if after.is_empty() => DEFAULT_PORT,
            None => return Err(cfg_err(format!("invalid host '{}'", host))),
        };
        (name.to_string(), port)
    } else if rest.matches(':').count() == 1 {
        let (n, p) = rest.split_once(':').unwrap();
        (n.to_string(), p.parse().map_err(|_| cfg_err(format!("invalid port in '{}'", host)))?)
    } else {
        // bare name or bare IPv6 address
        (rest.to_string(), DEFAULT_PORT)
    };
    if name.is_empty() || port == 0 {
        return Err(cfg_err(format!("invalid host '{}'", host)));
    }
    Ok(Endpoint { host: name, port, tls })
}

fn strip_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    if s.len() >= p.len() && s[..p.len()].eq_ignore_ascii_case(p) {
        Some(&s[p.len()..])
    } else {
        None
    }
}

#[derive(Debug, Clone, Default)]
pub struct TlsSettings {
    pub ca_file: Option<String>,
    pub server_name: Option<String>,
    pub client_cert: Option<String>,
    pub client_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ConnectOptions {
    pub endpoint: Endpoint,
    pub tls: TlsSettings,
    pub token: Option<String>,
    pub connect_timeout: Duration,
    pub network_timeout: Duration,
}

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(b),
            Stream::Tls(s) => s.read(b),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(b),
            Stream::Tls(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

pub struct Transport {
    stream: Stream,
    sock: TcpStream,
    next_id: u32,
    limits: FrameLimits,
    pub hello: HelloResult,
    pub peer: SocketAddr,
    lost: Option<WireError>,
}

#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn tls_config(t: &TlsSettings) -> Result<Arc<ClientConfig>, WireError> {
    let tls_err = |m: String| WireError::new(ErrorCode::Tls, m);
    let mut roots = RootCertStore::empty();
    match &t.ca_file {
        Some(ca) => {
            // A configured CA replaces the system trust store.
            let it = CertificateDer::pem_file_iter(ca).map_err(|e| tls_err(format!("cannot read CA file {}: {}", ca, e)))?;
            for c in it {
                let c = c.map_err(|e| tls_err(format!("invalid CA certificate in {}: {}", ca, e)))?;
                roots.add(c).map_err(|e| tls_err(format!("invalid CA certificate: {}", e)))?;
            }
        }
        None => {
            let res = rustls_native_certs::load_native_certs();
            for c in res.certs {
                let _ = roots.add(c);
            }
        }
    }
    if roots.is_empty() {
        return Err(tls_err("no trusted root certificates available; set DBGW_GatewayCA".into()));
    }
    let b = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| tls_err(e.to_string()))?
        .with_root_certificates(roots);
    let cfg = match (&t.client_cert, &t.client_key) {
        (Some(c), Some(k)) => {
            let certs: Result<Vec<_>, _> = CertificateDer::pem_file_iter(c)
                .map_err(|e| tls_err(format!("cannot read client certificate {}: {}", c, e)))?
                .collect();
            let certs = certs.map_err(|e| tls_err(format!("invalid client certificate: {}", e)))?;
            let key = PrivateKeyDer::from_pem_file(k).map_err(|e| tls_err(format!("cannot read client key {}: {}", k, e)))?;
            b.with_client_auth_cert(certs, key).map_err(|e| tls_err(e.to_string()))?
        }
        (None, None) => b.with_no_client_auth(),
        _ => return Err(cfg_err("DBGW_ClientCert and DBGW_ClientKey must be set together")),
    };
    Ok(Arc::new(cfg))
}

fn map_io(e: io::Error, what: &str) -> WireError {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            WireError::new(ErrorCode::Timeout, format!("{}: timed out", what))
        }
        _ => WireError::new(ErrorCode::ConnectionLost, format!("{}: {}", what, e)),
    }
}

impl Transport {
    pub fn connect(o: &ConnectOptions, client_name: &str) -> Result<Transport, WireError> {
        let ep = &o.endpoint;
        let addrs: Vec<SocketAddr> = (ep.host.as_str(), ep.port)
            .to_socket_addrs()
            .map_err(|e| WireError::new(ErrorCode::GatewayUnreachable, format!("cannot resolve gateway host '{}': {}", ep.host, e)))?
            .collect();
        if addrs.is_empty() {
            return Err(WireError::new(ErrorCode::GatewayUnreachable, format!("gateway host '{}' has no address", ep.host)));
        }
        let loopback = addrs.iter().all(|a| a.ip().is_loopback());
        let use_tls = match ep.tls {
            TlsMode::Require => true,
            TlsMode::Disable => {
                if !loopback {
                    return Err(cfg_err(
                        "plaintext gateway connections are allowed only to loopback addresses; remove tcp:// or DBGW_GatewayTLS=disable",
                    ));
                }
                false
            }
            TlsMode::Auto => !loopback,
        };
        let mut last = None;
        let mut sock = None;
        for a in &addrs {
            match TcpStream::connect_timeout(a, o.connect_timeout) {
                Ok(s) => {
                    sock = Some(s);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        let sock = sock.ok_or_else(|| {
            let e = last.map(|e| e.to_string()).unwrap_or_default();
            WireError::new(
                ErrorCode::GatewayUnreachable,
                format!("cannot connect to DBGateway at {}:{} ({}); is the gateway running?", ep.host, ep.port, e),
            )
            .retryable(true)
        })?;
        let peer = sock.peer_addr().map_err(|e| map_io(e, "connect"))?;
        let _ = sock.set_nodelay(true);
        sock.set_read_timeout(Some(o.connect_timeout)).map_err(|e| map_io(e, "connect"))?;
        sock.set_write_timeout(Some(o.network_timeout)).map_err(|e| map_io(e, "connect"))?;
        let ctl = sock.try_clone().map_err(|e| map_io(e, "connect"))?;
        let stream = if use_tls {
            let cfg = tls_config(&o.tls)?;
            let name = o.tls.server_name.clone().unwrap_or_else(|| ep.host.clone());
            let sn = ServerName::try_from(name.clone())
                .map_err(|_| WireError::new(ErrorCode::Tls, format!("invalid TLS server name '{}'", name)))?;
            let conn = ClientConnection::new(cfg, sn).map_err(|e| WireError::new(ErrorCode::Tls, e.to_string()))?;
            let mut s = StreamOwned::new(conn, sock);
            while s.conn.is_handshaking() {
                s.conn.complete_io(&mut s.sock).map_err(|e| {
                    if e.kind() == io::ErrorKind::InvalidData {
                        WireError::new(ErrorCode::Tls, format!("TLS handshake with gateway failed: {}", e))
                    } else {
                        map_io(e, "TLS handshake")
                    }
                })?;
            }
            Stream::Tls(Box::new(s))
        } else {
            Stream::Plain(sock)
        };
        let mut t = Transport {
            stream,
            sock: ctl,
            next_id: 1,
            limits: FrameLimits::default(),
            hello: HelloResult {
                server: String::new(),
                major: 0,
                minor: 0,
                session: String::new(),
                cancel_key: String::new(),
                auth_required: false,
                auth_methods: vec![],
            },
            peer,
            lost: None,
        };
        let (r, _) = t.call(
            &Request::Hello(Hello {
                client: client_name.to_string(),
                major: PROTOCOL_MAJOR,
                minor: PROTOCOL_MINOR,
                inline_max: None,
            }),
            vec![],
        )?;
        t.hello = r.into_result()?;
        if t.hello.auth_required {
            let token = o.token.clone().ok_or_else(|| {
                WireError::new(
                    ErrorCode::AuthFailed,
                    "the gateway requires authentication; set DBGW_GatewayToken in the connection string or the DBGATEWAY_TOKEN environment variable",
                )
            })?;
            let (r, _) = t.call(&Request::Auth { method: "token".into(), token }, vec![])?;
            r.into_result::<serde_json::Value>()?;
        }
        t.sock.set_read_timeout(Some(o.network_timeout)).map_err(|e| map_io(e, "configure"))?;
        Ok(t)
    }

    pub fn is_lost(&self) -> Option<&WireError> {
        self.lost.as_ref()
    }

    /// Send a request and wait for its response. Any transport failure
    /// leaves the stream in an unknown state, so the transport is marked lost.
    pub fn call(&mut self, req: &Request, blobs: Vec<Vec<u8>>) -> Result<(Response, Vec<Vec<u8>>), WireError> {
        if let Some(e) = &self.lost {
            return Err(WireError::new(
                ErrorCode::ConnectionLost,
                format!("the connection to the gateway was lost earlier ({}); close it and connect again", e.message),
            ));
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let json = serde_json::to_vec(req).map_err(|e| WireError::new(ErrorCode::Internal, e.to_string()))?;
        let r = write_message(&mut self.stream, &Message { request_id: id, json, blobs })
            .map_err(|e| map_io(e, "send to gateway"))
            .and_then(|_| read_message(&mut self.stream, &self.limits).map_err(|e| e.to_wire()));
        let msg = match r {
            Ok(m) => m,
            Err(e) => {
                self.lost = Some(e.clone());
                let _ = self.sock.shutdown(std::net::Shutdown::Both);
                return Err(e);
            }
        };
        if msg.request_id != id && msg.request_id != 0 {
            let e = WireError::new(ErrorCode::Protocol, "response does not match request");
            self.lost = Some(e.clone());
            return Err(e);
        }
        let resp: Response = serde_json::from_slice(&msg.json).map_err(|e| {
            let e = WireError::new(ErrorCode::Protocol, format!("invalid response: {}", e));
            self.lost = Some(e.clone());
            e
        })?;
        if msg.request_id == 0 {
            // Unsolicited error before closing (e.g. malformed frame).
            let e = resp.error.clone().unwrap_or_else(|| WireError::new(ErrorCode::Protocol, "gateway closed the session"));
            self.lost = Some(e.clone());
            return Err(e);
        }
        Ok((resp, msg.blobs))
    }

    pub fn close(mut self) {
        if self.lost.is_none() {
            let _ = self.call(&Request::Bye, vec![]);
        }
        let _ = self.sock.shutdown(std::net::Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_forms() {
        let e = parse_host("").unwrap();
        assert_eq!((e.host.as_str(), e.port, e.tls), ("127.0.0.1", DEFAULT_PORT, TlsMode::Auto));
        let e = parse_host("db.example.com:1234").unwrap();
        assert_eq!((e.host.as_str(), e.port), ("db.example.com", 1234));
        let e = parse_host("tls://gw").unwrap();
        assert_eq!((e.host.as_str(), e.port, e.tls), ("gw", DEFAULT_PORT, TlsMode::Require));
        let e = parse_host("TCP://localhost:5/").unwrap();
        assert_eq!((e.host.as_str(), e.port, e.tls), ("localhost", 5, TlsMode::Disable));
        let e = parse_host("[::1]:99").unwrap();
        assert_eq!((e.host.as_str(), e.port), ("::1", 99));
        let e = parse_host("::1").unwrap();
        assert_eq!((e.host.as_str(), e.port), ("::1", DEFAULT_PORT));
        assert!(parse_host("a:b").is_err());
        assert!(parse_host("a:0").is_err());
        assert!(parse_host("[::1").is_err());
    }
}
