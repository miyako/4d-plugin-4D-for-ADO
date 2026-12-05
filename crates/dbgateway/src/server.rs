//! TCP listener, TLS, session threads, cancellation registry and shutdown.

use crate::backend::{self, Backend, Canceller};
use crate::config::Config;
use crate::log::Level;
use crate::log_at;
use crate::pool::Pool;
use crate::session::Session;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ServerConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

pub type CancelSlot = Arc<Mutex<Option<Arc<dyn Canceller>>>>;

pub struct SessionEntry {
    pub key: String,
    pub canceller: CancelSlot,
    pub socket: TcpStream,
    pub busy: Arc<AtomicBool>,
}

pub struct Shared {
    pub cfg: Config,
    pub backends: Vec<Arc<dyn Backend>>,
    pub sessions: Mutex<HashMap<String, SessionEntry>>,
    pub active: AtomicUsize,
    pub shutting_down: AtomicBool,
    pub pool: Pool,
    pub started: Instant,
    pub total_sessions: AtomicU64,
    tls: Option<Arc<ServerConfig>>,
}

impl Shared {
    pub fn new(cfg: Config) -> Result<Arc<Shared>, String> {
        let tls = crate::tls::server_config(&cfg.tls)?;
        let backends = if cfg.odbc.enabled {
            backend::registry(cfg.odbc.driver_manager.clone())
        } else {
            vec![]
        };
        let pool = Pool::new(cfg.pool.enabled, cfg.pool.max_idle_per_key, cfg.pool.idle_secs);
        Ok(Arc::new(Shared {
            cfg,
            backends,
            sessions: Mutex::new(HashMap::new()),
            active: AtomicUsize::new(0),
            shutting_down: AtomicBool::new(false),
            pool,
            started: Instant::now(),
            total_sessions: AtomicU64::new(0),
            tls,
        }))
    }

    pub fn backend(&self, name: &str) -> Option<Arc<dyn Backend>> {
        self.backends.iter().find(|b| b.name() == name).cloned()
    }
}

pub struct ServerHandle {
    pub addrs: Vec<SocketAddr>,
    shared: Arc<Shared>,
    thread: Option<thread::JoinHandle<()>>,
}

impl ServerHandle {
    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Stop accepting, let in-flight requests finish for the grace period,
    /// then close every remaining session.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.shared.shutting_down.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    pub fn wait(mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start(cfg: Config) -> Result<ServerHandle, String> {
    let addrs = cfg.listen_addrs()?;
    let shared = Shared::new(cfg)?;
    let mut listeners = Vec::new();
    let mut bound = Vec::new();
    for a in addrs {
        let l = TcpListener::bind(a).map_err(|e| format!("cannot listen on {}: {}", a, e))?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        bound.push(l.local_addr().map_err(|e| e.to_string())?);
        listeners.push(l);
    }
    for a in &bound {
        log_at!(Level::Info, "listening", "addr" => a.to_string(), "tls" => shared.tls.is_some(),
            "auth" => shared.cfg.auth.mode.clone());
    }
    let sh = shared.clone();
    let thread = thread::Builder::new()
        .name("dbgw-accept".into())
        .spawn(move || accept_loop(sh, listeners))
        .map_err(|e| e.to_string())?;
    Ok(ServerHandle { addrs: bound, shared, thread: Some(thread) })
}

fn accept_loop(shared: Arc<Shared>, listeners: Vec<TcpListener>) {
    let hard_cap = shared.cfg.server.max_clients + 16;
    while !shared.shutting_down.load(Ordering::SeqCst) {
        let mut accepted = false;
        for l in &listeners {
            match l.accept() {
                Ok((sock, peer)) => {
                    accepted = true;
                    if shared.active.load(Ordering::SeqCst) >= hard_cap {
                        log_at!(Level::Warn, "connection refused: too many clients", "peer" => peer.to_string());
                        let _ = sock.shutdown(Shutdown::Both);
                        continue;
                    }
                    shared.active.fetch_add(1, Ordering::SeqCst);
                    shared.total_sessions.fetch_add(1, Ordering::Relaxed);
                    let sh = shared.clone();
                    let r = thread::Builder::new().name("dbgw-session".into()).spawn(move || {
                        serve_connection(&sh, sock, peer);
                        sh.active.fetch_sub(1, Ordering::SeqCst);
                    });
                    if r.is_err() {
                        shared.active.fetch_sub(1, Ordering::SeqCst);
                        log_at!(Level::Error, "cannot start session thread");
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => log_at!(Level::Warn, "accept failed", "error" => e.to_string()),
            }
        }
        if !accepted {
            thread::sleep(Duration::from_millis(25));
        }
    }
    drop(listeners);
    drain(&shared);
}

fn drain(shared: &Arc<Shared>) {
    let grace = Duration::from_secs(shared.cfg.server.shutdown_grace_secs);
    let deadline = Instant::now() + grace;
    log_at!(Level::Info, "shutting down", "sessions" => shared.active.load(Ordering::SeqCst));
    // Idle sessions are closed at once; busy ones get the grace period.
    loop {
        {
            let g = shared.sessions.lock().unwrap_or_else(|p| p.into_inner());
            for e in g.values() {
                if !e.busy.load(Ordering::SeqCst) || Instant::now() >= deadline {
                    if Instant::now() >= deadline {
                        if let Some(c) = e.canceller.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                            c.cancel();
                        }
                    }
                    let _ = e.socket.shutdown(Shutdown::Both);
                }
            }
        }
        if shared.active.load(Ordering::SeqCst) == 0 {
            break;
        }
        if Instant::now() >= deadline + Duration::from_secs(5) {
            log_at!(Level::Warn, "sessions still running after shutdown grace period",
                "sessions" => shared.active.load(Ordering::SeqCst));
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    shared.pool.clear();
    log_at!(Level::Info, "stopped");
}

fn serve_connection(shared: &Arc<Shared>, sock: TcpStream, peer: SocketAddr) {
    let _ = sock.set_nodelay(true);
    let _ = sock.set_nonblocking(false);
    let hs = Duration::from_secs(shared.cfg.server.handshake_timeout_secs.max(1));
    let _ = sock.set_read_timeout(Some(hs));
    let _ = sock.set_write_timeout(Some(Duration::from_secs(60)));
    let ctl = match sock.try_clone() {
        Ok(c) => c,
        Err(_) => return,
    };
    let stream = match &shared.tls {
        Some(cfg) => {
            let conn = match ServerConnection::new(cfg.clone()) {
                Ok(c) => c,
                Err(e) => {
                    log_at!(Level::Error, "TLS setup failed", "error" => e.to_string());
                    return;
                }
            };
            let mut s = StreamOwned::new(conn, sock);
            // Complete the handshake within the handshake timeout.
            while s.conn.is_handshaking() {
                if let Err(e) = s.conn.complete_io(&mut s.sock) {
                    log_at!(Level::Warn, "TLS handshake failed", "peer" => peer.to_string(), "error" => e.to_string());
                    return;
                }
            }
            Stream::Tls(Box::new(s))
        }
        None => Stream::Plain(sock),
    };
    let mut session = Session::new(shared.clone(), stream, ctl, peer);
    session.run();
}
