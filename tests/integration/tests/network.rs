//! Transport, security and lifecycle tests.

use dbgw_integration::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

#[test]
fn gateway_unavailable() {
    let p = proc_id();
    // Bind and drop to get a port with nothing listening.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let c = api::connect(p, &format!("127.0.0.1:{}", port), &sqlite_connstr());
    assert_eq!(c, 0);
    assert_eq!(api::error_code(p, 0), 1003);
    assert!(api::error_string(p, 0).contains("is the gateway running"));
}

#[test]
fn client_refuses_plaintext_to_remote_host() {
    let p = proc_id();
    assert_eq!(api::connect(p, "tcp://192.0.2.1:19790", "DSN=x"), 0);
    assert_eq!(api::error_code(p, 0), 1024);
    assert_eq!(api::connect(p, "192.0.2.1", "DSN=x;DBGW_GatewayTLS=disable"), 0);
    assert_eq!(api::error_code(p, 0), 1024);
}

#[test]
fn gateway_restart_invalidates_handles() {
    let (h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &sqlite_connstr());
    assert!(c > 0);
    let s = api::select(p, c, "SELECT 1");
    assert!(s > 0);
    h.shutdown();
    assert_eq!(api::next_row(p, s), 0);
    assert_err(p, c, 1004);
    // Stays lost; never pretends that old handles work.
    api::execute(p, c, "SELECT 1");
    assert_err(p, c, 1004);
    let (_h2, _host2) = start("");
    api::execute(p, c, "SELECT 1");
    assert_err(p, c, 1004);
    // Closing a lost connection releases the handle without crashing.
    api::close(p, c);
    assert_eq!(api::error_code(p, c), 0);
}

fn token_cfg(token: &str) -> String {
    format!(
        "[auth]\nmode=\"token\"\nfailure_delay_ms=10\ntoken_sha256=[\"{}\"]",
        dbgateway::auth::hash_token(token)
    )
}

#[test]
fn token_authentication() {
    let (_h, host) = start(&token_cfg("correct-horse-battery"));
    let p = proc_id();
    let cs = sqlite_connstr();
    assert_eq!(api::connect(p, &host, &cs), 0);
    assert_eq!(api::error_code(p, 0), 1008);
    assert_eq!(api::connect(p, &host, &format!("{};DBGW_GatewayToken=wrong", cs)), 0);
    assert_eq!(api::error_code(p, 0), 1008);
    let c = api::connect(p, &host, &format!("{};DBGW_GatewayToken=correct-horse-battery", cs));
    assert!(c > 0, "{}", api::error_string(p, 0));
    api::close(p, c);
}

struct Pki {
    dir: std::path::PathBuf,
}

impl Pki {
    fn path(&self, n: &str) -> String {
        self.dir.join(n).display().to_string()
    }
}

fn make_pki() -> Pki {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
    let dir = scratch_dir().join(format!("pki{}", proc_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::new(ca_params, ca_key);
    let srv_key = KeyPair::generate().unwrap();
    let srv = CertificateParams::new(vec!["localhost".into()]).unwrap().signed_by(&srv_key, &issuer).unwrap();
    let cli_key = KeyPair::generate().unwrap();
    let cli = CertificateParams::new(vec!["client".into()]).unwrap().signed_by(&cli_key, &issuer).unwrap();
    // An unrelated CA for negative tests.
    let other_key = KeyPair::generate().unwrap();
    let mut op = CertificateParams::new(Vec::<String>::new()).unwrap();
    op.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let other = op.self_signed(&other_key).unwrap();
    let w = |n: &str, s: String| std::fs::write(dir.join(n), s).unwrap();
    w("ca.pem", ca.pem());
    w("other-ca.pem", other.pem());
    w("server.pem", srv.pem());
    w("server.key", srv_key.serialize_pem());
    w("client.pem", cli.pem());
    w("client.key", cli_key.serialize_pem());
    Pki { dir }
}

#[test]
fn tls_server_and_client_verification() {
    let pki = make_pki();
    let (h, _) = start(&format!("[tls]\ncert='{}'\nkey='{}'", pki.path("server.pem"), pki.path("server.key")));
    let port = h.addrs[0].port();
    let p = proc_id();
    let cs = sqlite_connstr();
    let c = api::connect(p, &format!("tls://localhost:{}", port), &format!("{};DBGW_GatewayCA={}", cs, pki.path("ca.pem")));
    assert!(c > 0, "{}", api::error_string(p, 0));
    let s = api::select(p, c, "SELECT 'over tls'");
    api::next_row(p, s);
    assert_eq!(api::get_text(p, s, 0), "over tls");
    api::close(p, c);
    // Untrusted CA.
    let c = api::connect(p, &format!("tls://localhost:{}", port), &format!("{};DBGW_GatewayCA={}", cs, pki.path("other-ca.pem")));
    assert_eq!(c, 0);
    assert_eq!(api::error_code(p, 0), 1007, "{}", api::error_string(p, 0));
    // Name mismatch.
    let c = api::connect(
        p,
        &format!("tls://localhost:{}", port),
        &format!("{};DBGW_GatewayCA={};DBGW_GatewayServerName=other.example", cs, pki.path("ca.pem")),
    );
    assert_eq!(c, 0);
    assert_eq!(api::error_code(p, 0), 1007);
    // A plaintext client cannot talk to a TLS listener.
    let c = api::connect(p, &format!("tcp://127.0.0.1:{}", port), &cs);
    assert_eq!(c, 0);
    assert_ne!(api::error_code(p, 0), 0);
}

#[test]
fn mutual_tls() {
    let pki = make_pki();
    let (h, _) = start(&format!(
        "[tls]\ncert='{}'\nkey='{}'\nclient_ca='{}'",
        pki.path("server.pem"),
        pki.path("server.key"),
        pki.path("ca.pem")
    ));
    let port = h.addrs[0].port();
    let p = proc_id();
    let base = format!("{};DBGW_GatewayCA={}", sqlite_connstr(), pki.path("ca.pem"));
    assert_eq!(api::connect(p, &format!("tls://localhost:{}", port), &base), 0);
    assert_ne!(api::error_code(p, 0), 0);
    let c = api::connect(
        p,
        &format!("tls://localhost:{}", port),
        &format!("{};DBGW_ClientCert={};DBGW_ClientKey={}", base, pki.path("client.pem"), pki.path("client.key")),
    );
    assert!(c > 0, "{}", api::error_string(p, 0));
    api::close(p, c);
}

fn raw(host: &str) -> TcpStream {
    let s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s
}

fn read_all(mut s: TcpStream) -> Vec<u8> {
    let mut v = Vec::new();
    let _ = s.read_to_end(&mut v);
    v
}

#[test]
fn malformed_and_oversized_frames_are_rejected() {
    let (_h, host) = start("");
    // Garbage.
    let mut s = raw(&host);
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let resp = read_all(s);
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("protocol"), "{}", text);
    // 4 GiB length: rejected without allocating.
    let mut s = raw(&host);
    let mut hdr = vec![b'D', b'G', 1, 1, 0, 0, 0, 0, 0, 0, 0, 1];
    hdr.extend_from_slice(&u32::MAX.to_be_bytes());
    s.write_all(&hdr).unwrap();
    let text = String::from_utf8_lossy(&read_all(s)).to_string();
    assert!(text.contains("limit_exceeded"), "{}", text);
    // Valid frame, request before hello.
    let mut s = raw(&host);
    let mut buf = Vec::new();
    dbgw_protocol::frame::write_message(
        &mut buf,
        &dbgw_protocol::Message { request_id: 1, json: br#"{"op":"info"}"#.to_vec(), blobs: vec![] },
    )
    .unwrap();
    s.write_all(&buf).unwrap();
    let mut r = s.try_clone().unwrap();
    let m = dbgw_protocol::frame::read_message(&mut r, &Default::default()).unwrap();
    assert!(String::from_utf8_lossy(&m.json).contains("first request must be hello"));
    // Truncated frame then close: gateway must survive.
    let mut s = raw(&host);
    s.write_all(&[b'D', b'G', 1]).unwrap();
    drop(s);
    // The gateway still serves normal clients.
    let p = proc_id();
    let c = api::connect(p, &host, &sqlite_connstr());
    assert!(c > 0);
    api::close(p, c);
}

#[test]
fn idle_timeout_releases_session() {
    let (_h, host) = start("idle_timeout_secs=1");
    let p = proc_id();
    let c = api::connect(p, &host, &sqlite_connstr());
    assert!(c > 0);
    std::thread::sleep(Duration::from_millis(2500));
    api::execute(p, c, "SELECT 1");
    assert_err(p, c, 1004);
    api::close(p, c);
}

#[test]
fn concurrent_clients() {
    let (_h, host) = start("");
    let cs = sqlite_connstr();
    {
        let p = proc_id();
        let c = api::connect(p, &host, &cs);
        api::execute(p, c, "CREATE TABLE k (id INTEGER)");
        api::close(p, c);
    }
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let host = host.clone();
            let cs = format!("{};Timeout=10000", cs);
            std::thread::spawn(move || {
                let p = proc_id();
                let c = api::connect(p, &host, &cs);
                assert!(c > 0, "{}", api::error_string(p, 0));
                for j in 0..20 {
                    api::add_param(p, c, 1, dbgw_protocol::messages::ParamKind::Longint, api::ParamValue::Int(i * 100 + j));
                    api::execute(p, c, "INSERT INTO k VALUES (%1)");
                    assert_ok(p, c);
                }
                let s = api::select(p, c, "SELECT count(*) FROM k");
                assert_eq!(api::next_row(p, s), 1);
                api::close(p, c);
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let p = proc_id();
    let c = api::connect(p, &host, &cs);
    let s = api::select(p, c, "SELECT count(*) FROM k");
    api::next_row(p, s);
    assert_eq!(api::get_longint(p, s, 0), 160);
    api::close(p, c);
}

#[test]
fn cancel_running_query() {
    let (_h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &sqlite_connstr());
    assert!(c > 0);
    let t = std::thread::spawn(move || {
        let t0 = Instant::now();
        let s = api::select(
            p,
            c,
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x < 2000000000) SELECT count(*) FROM n",
        );
        let ok = s > 0 && api::next_row(p, s) == 1;
        (ok, api::error_code(p, c), t0.elapsed())
    });
    std::thread::sleep(Duration::from_millis(500));
    let cancelled = api::cancel(c).expect("cancel request");
    let (ok, code, elapsed) = t.join().unwrap();
    assert!(cancelled, "cancel was not delivered");
    assert!(!ok, "query should not complete");
    assert_ne!(code, 0);
    assert!(elapsed < Duration::from_secs(30));
    // The connection remains usable after a cancel.
    api::execute(p, c, "SELECT 1");
    assert_ok(p, c);
    api::close(p, c);
}

#[test]
fn graceful_shutdown_is_bounded() {
    let (h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &sqlite_connstr());
    assert!(c > 0);
    let t0 = Instant::now();
    h.shutdown();
    assert!(t0.elapsed() < Duration::from_secs(5));
    api::close(p, c);
}

#[test]
fn info_reports_backends() {
    let (_h, host) = start("");
    let mut t = dbgw_client::net::Transport::connect(
        &dbgw_client::net::ConnectOptions {
            endpoint: dbgw_client::net::parse_host(&host).unwrap(),
            tls: Default::default(),
            token: None,
            connect_timeout: Duration::from_secs(5),
            network_timeout: Duration::from_secs(5),
        },
        "test",
    )
    .unwrap();
    let (r, _) = t.call(&dbgw_protocol::Request::Info, vec![]).unwrap();
    let info: dbgw_protocol::InfoResult = r.into_result().unwrap();
    assert!(info.backends.iter().any(|b| b.name == "odbc" && b.available));
    assert!(info.backends.iter().any(|b| b.name == "ado"));
    t.close();
}
