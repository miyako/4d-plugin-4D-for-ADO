//! One client session: handshake, authentication and request dispatch.
//!
//! A session owns connections; a connection owns cursors. Everything is
//! released when the session ends (client close, network error, idle
//! timeout or gateway shutdown).

use crate::auth;
use crate::backend::{BoundParam, Cell, Connection, Cursor, FetchLimits, OpenSpec};
use crate::log::Level;
use crate::log_at;
use crate::pool::Pool;
use crate::server::{CancelSlot, SessionEntry, Shared, Stream};
use dbgw_protocol::frame::{read_message, write_message, FrameError, FrameLimits, Message};
use dbgw_protocol::messages::*;
use dbgw_protocol::sqltags::{self, Dialect};
use dbgw_protocol::value::{is_valid_date, Deferred, Value};
use dbgw_protocol::{connstr, ErrorCode, WireError, PROTOCOL_MAJOR, PROTOCOL_MINOR};
use std::collections::{BTreeMap, VecDeque};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_AUTH_FAILURES: u32 = 3;

enum Source {
    Streaming(Box<dyn Cursor>),
    Buffered(VecDeque<Vec<Cell>>),
    Done,
}

struct CursorState {
    source: Source,
    /// Last row sent, kept while it contains deferred values.
    last_row: Option<Vec<Cell>>,
}

struct ConnState {
    // Declared before `conn` so that cursors are dropped first.
    cursors: BTreeMap<u32, CursorState>,
    conn: Option<Box<dyn Connection>>,
    backend: String,
    multiple_cursors: bool,
    command_timeout: Option<u32>,
    pool_key: Option<String>,
}

impl ConnState {
    fn conn(&mut self) -> &mut Box<dyn Connection> {
        self.conn.as_mut().expect("connection present while state is alive")
    }
}

pub struct Session {
    shared: Arc<Shared>,
    stream: Stream,
    ctl: TcpStream,
    peer: SocketAddr,
    id: String,
    key: String,
    hello: bool,
    authed: bool,
    auth_failures: u32,
    inline_max: u64,
    next_id: u32,
    // Declared before nothing that depends on it; dropped explicitly in `run`.
    conns: BTreeMap<u32, ConnState>,
    cursor_conn: BTreeMap<u32, u32>,
    cancel_slot: CancelSlot,
    busy: Arc<AtomicBool>,
    limits: FrameLimits,
}

type R<T> = Result<T, WireError>;

impl Session {
    pub fn new(shared: Arc<Shared>, stream: Stream, ctl: TcpStream, peer: SocketAddr) -> Session {
        let l = &shared.cfg.limits;
        let limits = FrameLimits {
            max_json: l.max_json_bytes,
            max_chunk: dbgw_protocol::frame::DEFAULT_CHUNK * 4,
            max_blob: l.max_blob_bytes,
            max_total_blob: l.max_blob_bytes.saturating_mul(2),
            max_blobs: 4096,
        };
        let inline_max = l.default_inline_max;
        Session {
            shared,
            stream,
            ctl,
            peer,
            id: auth::random_hex(16),
            key: auth::random_hex(16),
            hello: false,
            authed: false,
            auth_failures: 0,
            inline_max,
            next_id: 1,
            conns: BTreeMap::new(),
            cursor_conn: BTreeMap::new(),
            cancel_slot: Arc::new(Mutex::new(None)),
            busy: Arc::new(AtomicBool::new(false)),
            limits,
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub fn run(&mut self) {
        let started = Instant::now();
        let mut registered = false;
        loop {
            let msg = match read_message(&mut self.stream, &self.limits) {
                Ok(m) => m,
                Err(FrameError::Eof) => break,
                Err(e) => {
                    let we = e.to_wire();
                    if matches!(e, FrameError::Protocol(_) | FrameError::TooLarge(_)) {
                        // Best effort: tell the client why, then close. The stream is
                        // no longer in a known state, so the session cannot continue.
                        log_at!(Level::Warn, "rejecting malformed frame", "peer" => self.peer.to_string(),
                            "session" => self.id.clone(), "error" => we.message.clone());
                        let _ = self.send(0, Response::err(we), vec![]);
                    } else {
                        log_at!(Level::Debug, "session read ended", "session" => self.id.clone(),
                            "error" => we.message.clone());
                    }
                    break;
                }
            };
            let req: Request = match serde_json::from_slice(&msg.json) {
                Ok(r) => r,
                Err(e) => {
                    let we = WireError::new(ErrorCode::Protocol, format!("invalid request: {}", e));
                    let _ = self.send(msg.request_id, Response::err(we), vec![]);
                    break;
                }
            };
            let op = req.op_name();
            let t0 = Instant::now();
            let mut close_after = matches!(req, Request::Bye);
            self.busy.store(true, Ordering::SeqCst);
            let (resp, blobs) = match self.dispatch(req, msg.blobs, &mut close_after) {
                Ok((r, b)) => (r, b),
                Err(e) => (Response::err(e.with_operation(op)), vec![]),
            };
            self.busy.store(false, Ordering::SeqCst);
            if !registered && self.hello {
                registered = true;
                self.register();
            }
            let ok = resp.ok;
            if log_enabled_debug() || !ok {
                let lvl = if ok { Level::Debug } else { Level::Info };
                log_at!(lvl, "request", "session" => self.id.clone(), "op" => op,
                    "ok" => ok, "ms" => t0.elapsed().as_millis() as u64,
                    "category" => resp.error.as_ref().map(|e| e.category.clone()),
                    "native" => resp.error.as_ref().and_then(|e| e.sqlstate.clone()));
            }
            if self.send(msg.request_id, resp, blobs).is_err() {
                break;
            }
            if close_after || self.shared.shutting_down.load(Ordering::SeqCst) {
                break;
            }
        }
        if registered {
            self.shared.sessions.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.id);
        }
        // Release cursors before connections, and return poolable connections.
        let ids: Vec<u32> = self.conns.keys().copied().collect();
        for id in ids {
            self.close_conn(id);
        }
        log_at!(Level::Info, "session closed", "session" => self.id.clone(), "peer" => self.peer.to_string(),
            "seconds" => started.elapsed().as_secs());
    }

    fn register(&mut self) {
        if let Ok(sock) = self.ctl.try_clone() {
            self.shared.sessions.lock().unwrap_or_else(|p| p.into_inner()).insert(
                self.id.clone(),
                SessionEntry {
                    key: self.key.clone(),
                    canceller: self.cancel_slot.clone(),
                    socket: sock,
                    busy: self.busy.clone(),
                },
            );
        }
    }

    fn send(&mut self, request_id: u32, resp: Response, blobs: Vec<Vec<u8>>) -> std::io::Result<()> {
        let json = serde_json::to_vec(&resp).unwrap_or_else(|_| br#"{"ok":false}"#.to_vec());
        write_message(&mut self.stream, &Message { request_id, json, blobs })
    }

    fn dispatch(&mut self, req: Request, blobs: Vec<Vec<u8>>, close_after: &mut bool) -> R<(Response, Vec<Vec<u8>>)> {
        // Handshake state machine.
        match &req {
            Request::Hello(_) => {}
            _ if !self.hello => return Err(WireError::new(ErrorCode::Protocol, "first request must be hello")),
            Request::Cancel { .. } => {
                *close_after = true;
            }
            Request::Auth { .. } | Request::Ping | Request::Bye => {}
            _ if !self.authed => return Err(WireError::new(ErrorCode::AuthFailed, "authentication required")),
            _ => {}
        }
        let ok = |v: &dyn erased::Ser| -> R<(Response, Vec<Vec<u8>>)> { Ok((v.response(), vec![])) };
        match req {
            Request::Hello(h) => {
                if self.hello {
                    return Err(WireError::new(ErrorCode::Protocol, "duplicate hello"));
                }
                if h.major != PROTOCOL_MAJOR {
                    return Err(WireError::new(
                        ErrorCode::VersionMismatch,
                        format!("client protocol {}.{} is not supported (gateway speaks {}.x)", h.major, h.minor, PROTOCOL_MAJOR),
                    ));
                }
                if let Some(m) = h.inline_max {
                    self.inline_max = m.min(self.shared.cfg.limits.max_fetch_bytes as u64);
                }
                self.hello = true;
                let auth_required = self.shared.cfg.auth.mode == "token";
                self.authed = !auth_required;
                let _ = self.ctl.set_read_timeout(Some(Duration::from_secs(
                    if auth_required { self.shared.cfg.server.handshake_timeout_secs.max(1) } else { self.idle_secs() },
                )));
                log_at!(Level::Info, "session opened", "session" => self.id.clone(), "peer" => self.peer.to_string(),
                    "client" => h.client.chars().take(64).collect::<String>());
                ok(&HelloResult {
                    server: format!("dbgateway {}", env!("CARGO_PKG_VERSION")),
                    major: PROTOCOL_MAJOR,
                    minor: PROTOCOL_MINOR,
                    session: self.id.clone(),
                    cancel_key: self.key.clone(),
                    auth_required,
                    auth_methods: if auth_required { vec!["token".into()] } else { vec![] },
                })
            }
            Request::Auth { method, token } => {
                if self.authed {
                    return ok(&Empty {});
                }
                if method != "token" || !auth::verify(&token, &self.shared.cfg.auth.token_sha256) {
                    self.auth_failures += 1;
                    std::thread::sleep(Duration::from_millis(self.shared.cfg.auth.failure_delay_ms));
                    log_at!(Level::Warn, "authentication failed", "peer" => self.peer.to_string(),
                        "session" => self.id.clone());
                    if self.auth_failures >= MAX_AUTH_FAILURES {
                        *close_after = true;
                    }
                    return Err(WireError::new(ErrorCode::AuthFailed, "authentication failed"));
                }
                self.authed = true;
                let _ = self.ctl.set_read_timeout(Some(Duration::from_secs(self.idle_secs())));
                ok(&Empty {})
            }
            Request::Ping => ok(&Empty {}),
            Request::Bye => ok(&Empty {}),
            Request::Cancel { session, key } => {
                let reg = self.shared.sessions.lock().unwrap_or_else(|p| p.into_inner());
                let mut cancelled = false;
                if let Some(e) = reg.get(&session) {
                    if auth::ct_eq(e.key.as_bytes(), key.as_bytes()) {
                        if let Some(c) = e.canceller.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                            cancelled = c.cancel();
                        }
                    } else {
                        return Err(WireError::new(ErrorCode::AuthFailed, "invalid cancel key"));
                    }
                }
                ok(&serde_json::json!({ "cancelled": cancelled }))
            }
            Request::Info => ok(&self.info()),
            Request::Open(o) => self.open(o).map(|r| (Response::ok(&r), vec![])),
            Request::Close { conn } => {
                if !self.conns.contains_key(&conn) {
                    return Err(WireError::new(ErrorCode::InvalidConnection, format!("unknown connection {}", conn)));
                }
                self.close_conn(conn);
                ok(&Empty {})
            }
            Request::Query { conn, sql, params } => {
                let r = self.query(conn, &sql, params, blobs)?;
                Ok((Response::ok(&r), vec![]))
            }
            Request::Exec { conn, sql, params } => {
                let r = self.exec(conn, &sql, params, blobs)?;
                Ok((Response::ok(&r), vec![]))
            }
            Request::Fetch { cursor, max_rows } => self.fetch(cursor, max_rows),
            Request::GetValue { cursor, column } => self.get_value(cursor, column),
            Request::CloseCursor { cursor } => {
                let cid = self
                    .cursor_conn
                    .remove(&cursor)
                    .ok_or_else(|| WireError::new(ErrorCode::InvalidSelection, format!("unknown cursor {}", cursor)))?;
                if let Some(c) = self.conns.get_mut(&cid) {
                    c.cursors.remove(&cursor);
                }
                ok(&Empty {})
            }
        }
    }

    fn idle_secs(&self) -> u64 {
        self.shared.cfg.server.idle_timeout_secs.max(1)
    }

    fn info(&self) -> InfoResult {
        let backends = ["odbc", "oledb", "ado"]
            .iter()
            .map(|n| match self.shared.backend(n) {
                Some(b) => match b.check_available() {
                    Ok(d) => BackendInfo { name: n.to_string(), available: true, detail: Some(d) },
                    Err(e) => BackendInfo { name: n.to_string(), available: false, detail: Some(e.message) },
                },
                None => BackendInfo {
                    name: n.to_string(),
                    available: false,
                    detail: Some(unavailable_reason(n).into()),
                },
            })
            .collect();
        let l = &self.shared.cfg.limits;
        let s = &self.shared.cfg.server;
        InfoResult {
            server: format!("dbgateway {}", env!("CARGO_PKG_VERSION")),
            version: format!("{}.{}", PROTOCOL_MAJOR, PROTOCOL_MINOR),
            backends,
            limits: serde_json::json!({
                "max_clients": s.max_clients,
                "max_connections_per_session": s.max_connections_per_session,
                "max_cursors_per_connection": s.max_cursors_per_connection,
                "idle_timeout_secs": s.idle_timeout_secs,
                "max_json_bytes": l.max_json_bytes,
                "max_blob_bytes": l.max_blob_bytes,
                "max_cell_bytes": l.max_cell_bytes,
                "max_fetch_bytes": l.max_fetch_bytes,
                "max_fetch_rows": l.max_fetch_rows,
                "max_buffered_bytes": l.max_buffered_bytes,
                "query_timeout_secs": l.query_timeout_secs,
                "login_timeout_secs": l.login_timeout_secs,
            }),
            sessions: self.shared.active.load(Ordering::SeqCst) as u32,
            pool: Some(self.shared.pool.stats()),
        }
    }

    fn open(&mut self, o: Open) -> R<OpenResult> {
        if self.conns.len() >= self.shared.cfg.server.max_connections_per_session {
            return Err(WireError::new(
                ErrorCode::LimitExceeded,
                format!("at most {} connections per session", self.shared.cfg.server.max_connections_per_session),
            ));
        }
        let backend_name = match o.backend.as_str() {
            "auto" | "" => {
                let split = connstr::split(&o.conn_str).map_err(|e| WireError::new(ErrorCode::InvalidArgument, e.0))?;
                connstr::select_backend(&split).map_err(|e| WireError::new(ErrorCode::InvalidArgument, e.0))?
            }
            b => b.to_string(),
        };
        let backend = self.shared.backend(&backend_name).ok_or_else(|| {
            WireError::new(ErrorCode::BackendUnavailable, unavailable_reason(&backend_name)).with_backend(&backend_name)
        })?;
        let login_timeout = o.login_timeout.or(Some(self.shared.cfg.limits.login_timeout_secs).filter(|t| *t > 0));
        let command_timeout = o.command_timeout.or(Some(self.shared.cfg.limits.query_timeout_secs).filter(|t| *t > 0));
        let pool_key = if self.shared.pool.enabled() {
            Some(Pool::key(&backend_name, &o.conn_str, login_timeout))
        } else {
            None
        };
        let t0 = Instant::now();
        let conn = match pool_key.as_ref().and_then(|k| self.shared.pool.take(k)) {
            Some(c) => c,
            None => backend.connect(&OpenSpec {
                conn_str: o.conn_str.clone(),
                login_timeout,
                command_timeout,
                app_name: o.app_name.clone(),
            })?,
        };
        let caps = conn.capabilities();
        let id = self.alloc_id();
        log_at!(Level::Info, "connection opened", "session" => self.id.clone(), "conn" => id,
            "backend" => backend_name.clone(), "dbms" => conn.dbms_name(), "driver" => conn.driver_name(),
            "conn_str" => connstr::redact(&o.conn_str), "ms" => t0.elapsed().as_millis() as u64);
        let result = OpenResult {
            conn: id,
            backend: backend_name.clone(),
            capabilities: caps.clone(),
            dbms_name: conn.dbms_name(),
            driver_name: conn.driver_name(),
        };
        self.conns.insert(
            id,
            ConnState {
                cursors: BTreeMap::new(),
                conn: Some(conn),
                backend: backend_name,
                multiple_cursors: caps.multiple_active_cursors,
                command_timeout,
                pool_key,
            },
        );
        Ok(result)
    }

    fn close_conn(&mut self, id: u32) {
        if let Some(mut st) = self.conns.remove(&id) {
            log_at!(Level::Debug, "connection closed", "session" => self.id.clone(), "conn" => id,
                "backend" => st.backend.clone(), "cursors" => st.cursors.len());
            let ids: Vec<u32> = st.cursors.keys().copied().collect();
            for c in ids {
                self.cursor_conn.remove(&c);
            }
            st.cursors.clear();
            if let (Some(key), Some(conn)) = (st.pool_key.take(), st.conn.take()) {
                self.shared.pool.put(key, conn);
            }
        }
    }

    fn bind_params(&self, params: Vec<Param>, blobs: &mut [Option<Vec<u8>>]) -> R<BTreeMap<u32, BoundParam>> {
        let mut m = BTreeMap::new();
        for p in params {
            if p.tag == 0 || p.tag > sqltags::MAX_TAG {
                return Err(WireError::new(ErrorCode::InvalidArgument, format!("invalid parameter tag {}", p.tag)));
            }
            let cell = match p.value {
                Value::Null => Cell::Null,
                Value::Int(i) => Cell::Int(i),
                Value::Float(f) => Cell::Float(f),
                Value::Text(s) => Cell::Text(s),
                Value::Date(d) => {
                    if !is_valid_date(&d) {
                        return Err(WireError::new(ErrorCode::Conversion, format!("parameter %{}: invalid date", p.tag)));
                    }
                    Cell::Date(d)
                }
                Value::Binary(i) => {
                    let b = blobs
                        .get_mut(i as usize)
                        .and_then(|b| b.take())
                        .ok_or_else(|| WireError::new(ErrorCode::Protocol, format!("parameter %{} references missing blob {}", p.tag, i)))?;
                    Cell::Bytes(b)
                }
                v => {
                    return Err(WireError::new(
                        ErrorCode::Protocol,
                        format!("parameter %{}: value type {} not accepted", p.tag, v.kind_name()),
                    ))
                }
            };
            m.insert(p.tag, BoundParam { tag: p.tag, kind: p.kind, cell });
        }
        Ok(m)
    }

    /// Translate tags to native markers and order the bound values.
    fn prepare(&self, sql: &str, params: Vec<Param>, blobs: Vec<Vec<u8>>) -> R<(String, Vec<BoundParam>)> {
        let mut blobs: Vec<Option<Vec<u8>>> = blobs.into_iter().map(Some).collect();
        let bound = self.bind_params(params, &mut blobs)?;
        let scanned = sqltags::scan(sql, &Dialect::default());
        if bound.is_empty() {
            // Without registered parameters the SQL is sent verbatim, unless it
            // clearly references a tag.
            if let Ok(s) = &scanned {
                if let Some(&t) = s.markers.first() {
                    return Err(WireError::new(
                        ErrorCode::MissingParameter,
                        format!("no value was added for parameter tag %{}", t),
                    ));
                }
            }
            return Ok((sql.to_string(), vec![]));
        }
        let s = scanned.map_err(|e| WireError::new(ErrorCode::TagSyntax, e.to_string()))?;
        sqltags::check_for_binding(&s).map_err(|e| WireError::new(ErrorCode::TagSyntax, e.to_string()))?;
        if !s.has_tags() {
            return Ok((sql.to_string(), vec![]));
        }
        if let Some(t) = sqltags::first_missing(&s, |t| bound.contains_key(&t)) {
            return Err(WireError::new(ErrorCode::MissingParameter, format!("no value was added for parameter tag %{}", t)));
        }
        let ordered = s.markers.iter().map(|t| bound[t].clone()).collect();
        Ok((s.sql, ordered))
    }

    /// For drivers that allow a single active statement, buffer every open
    /// streaming cursor of the connection before running another statement.
    fn materialize_others(&mut self, conn: u32) -> R<()> {
        let max = self.shared.cfg.limits.max_buffered_bytes;
        let st = self.conns.get_mut(&conn).expect("checked");
        if st.multiple_cursors {
            return Ok(());
        }
        for (cid, cur) in st.cursors.iter_mut() {
            if let Source::Streaming(c) = &mut cur.source {
                let mut rows = VecDeque::new();
                let mut bytes = 0usize;
                loop {
                    match c.next_row() {
                        Ok(Some(r)) => {
                            bytes += r.iter().map(|c| c.approx_size()).sum::<usize>();
                            if bytes > max {
                                cur.source = Source::Done;
                                return Err(WireError::new(
                                    ErrorCode::LimitExceeded,
                                    format!(
                                        "the driver allows one active statement; buffering open selection {} exceeded {} bytes",
                                        cid, max
                                    ),
                                ));
                            }
                            rows.push_back(r);
                        }
                        Ok(None) => break,
                        Err(e) => {
                            cur.source = Source::Done;
                            return Err(e);
                        }
                    }
                }
                cur.source = Source::Buffered(rows);
            }
        }
        Ok(())
    }

    fn with_cancel<T>(&mut self, conn: u32, f: impl FnOnce(&mut ConnState) -> R<T>) -> R<T> {
        let st = self.conns.get_mut(&conn).expect("checked");
        *self.cancel_slot.lock().unwrap_or_else(|p| p.into_inner()) = st.conn().canceller();
        let r = f(st);
        *self.cancel_slot.lock().unwrap_or_else(|p| p.into_inner()) = None;
        r
    }

    fn check_conn(&self, conn: u32) -> R<()> {
        if self.conns.contains_key(&conn) {
            Ok(())
        } else {
            Err(WireError::new(ErrorCode::InvalidConnection, format!("unknown connection {}", conn)))
        }
    }

    fn log_sql(&self, conn: u32, sql: &str) {
        if self.shared.cfg.log.log_sql {
            log_at!(Level::Info, "sql", "session" => self.id.clone(), "conn" => conn, "sql" => sql);
        }
    }

    fn query(&mut self, conn: u32, sql: &str, params: Vec<Param>, blobs: Vec<Vec<u8>>) -> R<QueryResult> {
        self.check_conn(conn)?;
        let (native_sql, ordered) = self.prepare(sql, params, blobs)?;
        let max_cursors = self.shared.cfg.server.max_cursors_per_connection;
        if self.conns[&conn].cursors.len() >= max_cursors {
            return Err(WireError::new(
                ErrorCode::LimitExceeded,
                format!("at most {} open selections per connection", max_cursors),
            ));
        }
        self.materialize_others(conn)?;
        self.log_sql(conn, &native_sql);
        let limits = FetchLimits { max_cell_bytes: self.shared.cfg.limits.max_cell_bytes };
        let cursor = self.with_cancel(conn, |st| {
            let t = st.command_timeout;
            st.conn().query(&native_sql, &ordered, t, limits)
        })?;
        let columns = cursor.columns().to_vec();
        let id = self.alloc_id();
        let st = self.conns.get_mut(&conn).expect("checked");
        st.cursors.insert(id, CursorState { source: Source::Streaming(cursor), last_row: None });
        self.cursor_conn.insert(id, conn);
        Ok(QueryResult { cursor: id, columns })
    }

    fn exec(&mut self, conn: u32, sql: &str, params: Vec<Param>, blobs: Vec<Vec<u8>>) -> R<ExecResult> {
        self.check_conn(conn)?;
        let (native_sql, ordered) = self.prepare(sql, params, blobs)?;
        self.materialize_others(conn)?;
        self.log_sql(conn, &native_sql);
        let n = self.with_cancel(conn, |st| {
            let t = st.command_timeout;
            st.conn().exec(&native_sql, &ordered, t)
        })?;
        Ok(ExecResult { rows_affected: n })
    }

    fn cursor_mut(&mut self, cursor: u32) -> R<&mut CursorState> {
        let cid = *self
            .cursor_conn
            .get(&cursor)
            .ok_or_else(|| WireError::new(ErrorCode::InvalidSelection, format!("unknown cursor {}", cursor)))?;
        self.conns
            .get_mut(&cid)
            .and_then(|c| c.cursors.get_mut(&cursor))
            .ok_or_else(|| WireError::new(ErrorCode::InvalidSelection, format!("unknown cursor {}", cursor)))
    }

    fn fetch(&mut self, cursor: u32, max_rows: u32) -> R<(Response, Vec<Vec<u8>>)> {
        let max_rows = max_rows.clamp(1, self.shared.cfg.limits.max_fetch_rows.max(1)) as usize;
        let max_bytes = self.shared.cfg.limits.max_fetch_bytes;
        let inline_max = self.inline_max;
        let cancel_conn = *self.cursor_conn.get(&cursor).unwrap_or(&0);
        if let Some(st) = self.conns.get_mut(&cancel_conn) {
            *self.cancel_slot.lock().unwrap_or_else(|p| p.into_inner()) = st.conn().canceller();
        }
        let cur = self.cursor_mut(cursor);
        let r = (|| {
            let cur = cur?;
            cur.last_row = None;
            let mut rows = Vec::new();
            let mut blobs: Vec<Vec<u8>> = Vec::new();
            let mut bytes = 0usize;
            let mut done = false;
            while rows.len() < max_rows && (rows.is_empty() || bytes < max_bytes) {
                let next = match &mut cur.source {
                    Source::Done => None,
                    Source::Buffered(q) => q.pop_front(),
                    Source::Streaming(c) => match c.next_row() {
                        Ok(r) => r,
                        Err(e) => {
                            cur.source = Source::Done;
                            return Err(e);
                        }
                    },
                };
                let row = match next {
                    Some(r) => r,
                    None => {
                        cur.source = Source::Done;
                        done = true;
                        break;
                    }
                };
                let mut out = Vec::with_capacity(row.len());
                let mut deferred = false;
                for cell in &row {
                    let v = match cell {
                        Cell::Bytes(b) if b.len() as u64 > inline_max => {
                            deferred = true;
                            Value::Deferred(Deferred { len: b.len() as u64, binary: true })
                        }
                        Cell::Text(s) if s.len() as u64 > inline_max => {
                            deferred = true;
                            Value::Deferred(Deferred { len: s.len() as u64, binary: false })
                        }
                        Cell::Bytes(b) => {
                            bytes += b.len();
                            blobs.push(b.clone());
                            Value::Binary((blobs.len() - 1) as u32)
                        }
                        c => {
                            bytes += c.approx_size();
                            cell_to_value(c)
                        }
                    };
                    out.push(v);
                }
                rows.push(out);
                if deferred {
                    // Keep the row so that the client can fetch its large values;
                    // end the batch here so the row stays current.
                    cur.last_row = Some(row);
                    break;
                }
            }
            Ok((Response::ok(&FetchResult { rows, done }), blobs))
        })();
        *self.cancel_slot.lock().unwrap_or_else(|p| p.into_inner()) = None;
        r
    }

    fn get_value(&mut self, cursor: u32, column: u32) -> R<(Response, Vec<Vec<u8>>)> {
        let cur = self.cursor_mut(cursor)?;
        let row = cur
            .last_row
            .as_ref()
            .ok_or_else(|| WireError::new(ErrorCode::NoCurrentRow, "no deferred values on the current row"))?;
        let cell = row
            .get(column as usize)
            .ok_or_else(|| WireError::new(ErrorCode::FieldIndex, format!("column {} out of range", column)))?;
        Ok(match cell {
            Cell::Bytes(b) => (Response::ok(&ValueResult { value: Value::Binary(0) }), vec![b.clone()]),
            c => (Response::ok(&ValueResult { value: cell_to_value(c) }), vec![]),
        })
    }
}

fn log_enabled_debug() -> bool {
    crate::log::enabled(Level::Debug)
}

pub fn unavailable_reason(backend: &str) -> &'static str {
    match backend {
        "oledb" | "ado" if !cfg!(windows) => "the OLE DB and ADO backends exist only on Windows; use DBGW_Backend=odbc",
        "oledb" | "ado" => "the OLE DB and ADO backends are not included in this gateway build",
        "odbc" => "the ODBC backend is disabled in the gateway configuration",
        _ => "unknown backend",
    }
}

fn cell_to_value(c: &Cell) -> Value {
    match c {
        Cell::Null => Value::Null,
        Cell::Bool(b) => Value::Bool(*b),
        Cell::Int(i) => Value::Int(*i),
        Cell::Decimal(s) => Value::Decimal(s.clone()),
        Cell::Float(f) => Value::Float(*f),
        Cell::Text(s) => Value::Text(s.clone()),
        Cell::Date(d) => Value::Date(*d),
        Cell::Time(t) => Value::Time(*t),
        Cell::Timestamp(t) => Value::Timestamp(*t),
        Cell::Bytes(_) => Value::Null, // never reached: binary handled by caller
    }
}

/// Tiny helper so that `ok(&x)` accepts any serializable result.
mod erased {
    use dbgw_protocol::messages::Response;
    pub trait Ser {
        fn response(&self) -> Response;
    }
    impl<T: serde::Serialize> Ser for T {
        fn response(&self) -> Response {
            Response::ok(self)
        }
    }
}
