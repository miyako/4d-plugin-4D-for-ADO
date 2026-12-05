//! The 27 legacy commands, implemented over the gateway protocol.
//!
//! Every function takes the calling 4D process number (`proc`) so that errors
//! that cannot be attached to a connection (failed connect, unknown handles)
//! are kept per process. See docs/design.md §6 for the error-state rules.

use crate::convert::{self, CVal, Target};
use crate::net::{self, ConnectOptions, TlsMode, TlsSettings, Transport};
use dbgw_protocol::connstr;
use dbgw_protocol::messages::*;
use dbgw_protocol::value::{Date, Value};
use dbgw_protocol::{ErrorCode, WireError};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub type Handle = i32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NullPolicy {
    /// NULL reads as the empty value of the destination type; no error.
    Empty,
    /// NULL reads as the empty value and records error 1014 (null_value).
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParamValue {
    Text(String),
    Int(i64),
    Real(f64),
    /// `None` is the empty 4D date, bound as SQL NULL.
    Date(Option<Date>),
    Bytes(Vec<u8>),
}

struct Selection {
    cursor: u32,
    columns: Vec<Column>,
    buffer: VecDeque<Vec<CVal>>,
    current: Option<Vec<CVal>>,
    done: bool,
}

struct Conn {
    transport: Option<Transport>,
    remote: u32,
    last_error: Option<WireError>,
    params: BTreeMap<u32, (ParamKind, ParamValue)>,
    sels: HashMap<Handle, Selection>,
    null_policy: NullPolicy,
    fetch_rows: u32,
}

/// What a side connection needs to cancel the running request.
#[derive(Clone)]
struct CancelInfo {
    opts: ConnectOptions,
    session: String,
    key: String,
}

struct Registry {
    next: i32,
    conns: HashMap<Handle, (Arc<Mutex<Conn>>, CancelInfo)>,
    sel_owner: HashMap<Handle, Handle>,
    proc_errors: HashMap<i32, WireError>,
}

fn registry() -> MutexGuard<'static, Registry> {
    static REG: OnceLock<Mutex<Registry>> = OnceLock::new();
    REG.get_or_init(|| {
        // Random start so handles from different runs do not coincide.
        let mut b = [0u8; 4];
        let _ = getrandom::getrandom(&mut b);
        let start = (u32::from_ne_bytes(b) % (1 << 24)) as i32 + 1;
        Mutex::new(Registry { next: start, conns: HashMap::new(), sel_owner: HashMap::new(), proc_errors: HashMap::new() })
    })
    .lock()
    .unwrap_or_else(|p| p.into_inner())
}

impl Registry {
    /// Positive, never zero, unique among live handles of both kinds, and
    /// not reused until the 31-bit space wraps.
    fn alloc(&mut self) -> Handle {
        loop {
            let h = self.next;
            self.next = if self.next == i32::MAX { 1 } else { self.next + 1 };
            if !self.conns.contains_key(&h) && !self.sel_owner.contains_key(&h) {
                return h;
            }
        }
    }
}

fn set_proc_error(proc: i32, e: WireError) {
    registry().proc_errors.insert(proc, e);
}

fn invalid_conn(conn: Handle) -> WireError {
    WireError::new(ErrorCode::InvalidConnection, format!("invalid connection ID {}", conn))
}

fn invalid_sel(sel: Handle) -> WireError {
    WireError::new(ErrorCode::InvalidSelection, format!("invalid selection ID {}", sel))
}

fn lookup_conn(conn: Handle) -> Option<Arc<Mutex<Conn>>> {
    registry().conns.get(&conn).map(|(c, _)| c.clone())
}

fn lock(c: &Arc<Mutex<Conn>>) -> MutexGuard<'_, Conn> {
    c.lock().unwrap_or_else(|p| p.into_inner())
}

/// Run `f` on a connection, recording the outcome as its last error.
fn with_conn<T>(proc: i32, conn: Handle, default: T, f: impl FnOnce(&mut Conn) -> Result<T, WireError>) -> T {
    let Some(c) = lookup_conn(conn) else {
        set_proc_error(proc, invalid_conn(conn));
        return default;
    };
    let mut g = lock(&c);
    match f(&mut g) {
        Ok(v) => {
            g.last_error = None;
            v
        }
        Err(e) => {
            g.last_error = Some(e);
            default
        }
    }
}

/// Run `f` on a selection; errors are recorded on the owning connection.
fn with_sel<T>(proc: i32, sel: Handle, default: T, f: impl FnOnce(&mut Conn, Handle) -> Result<T, WireError>) -> T {
    let owner = registry().sel_owner.get(&sel).copied();
    let Some(conn) = owner else {
        set_proc_error(proc, invalid_sel(sel));
        return default;
    };
    with_conn(proc, conn, default, |c| f(c, sel))
}

impl Conn {
    fn transport(&mut self) -> Result<&mut Transport, WireError> {
        self.transport
            .as_mut()
            .ok_or_else(|| WireError::new(ErrorCode::ConnectionLost, "connection is closed"))
    }

    fn call(&mut self, req: Request, blobs: Vec<Vec<u8>>) -> Result<(Response, Vec<Vec<u8>>), WireError> {
        self.transport()?.call(&req, blobs)
    }

    fn sel(&mut self, sel: Handle) -> Result<&mut Selection, WireError> {
        self.sels.get_mut(&sel).ok_or_else(|| invalid_sel(sel))
    }

    fn params_for_wire(&self) -> (Vec<Param>, Vec<Vec<u8>>) {
        let mut ps = Vec::new();
        let mut blobs = Vec::new();
        for (tag, (kind, v)) in &self.params {
            let value = match v {
                ParamValue::Text(s) => Value::Text(s.clone()),
                ParamValue::Int(i) => Value::Int(*i),
                ParamValue::Real(f) => Value::Float(*f),
                ParamValue::Date(Some(d)) => Value::Date(*d),
                ParamValue::Date(None) => Value::Null,
                ParamValue::Bytes(b) => {
                    blobs.push(b.clone());
                    Value::Binary((blobs.len() - 1) as u32)
                }
            };
            ps.push(Param { tag: *tag, kind: *kind, value });
        }
        (ps, blobs)
    }
}

// ---------------------------------------------------------------------------
// Connection commands

struct Options {
    connect: ConnectOptions,
    open: Open,
    null_policy: NullPolicy,
    fetch_rows: u32,
}

fn parse_secs(split: &connstr::Split, key: &str) -> Result<Option<u32>, WireError> {
    match split.get(key) {
        None => Ok(None),
        Some(v) => v
            .trim()
            .parse::<u32>()
            .map(Some)
            .map_err(|_| WireError::new(ErrorCode::Config, format!("{} must be a whole number of seconds", key))),
    }
}

fn options(host: &str, conn_str: &str) -> Result<Options, WireError> {
    let split = connstr::split(conn_str).map_err(|e| WireError::new(ErrorCode::InvalidArgument, e.0))?;
    let backend = connstr::select_backend(&split).map_err(|e| WireError::new(ErrorCode::InvalidArgument, e.0))?;
    let mut endpoint = net::parse_host(host)?;
    if let Some(m) = split.get("DBGW_GatewayTLS") {
        let mode = match m.trim().to_ascii_lowercase().as_str() {
            "auto" => TlsMode::Auto,
            "require" | "yes" | "true" => TlsMode::Require,
            "disable" | "no" | "false" => TlsMode::Disable,
            _ => return Err(WireError::new(ErrorCode::Config, "DBGW_GatewayTLS must be auto, require or disable")),
        };
        if endpoint.tls != TlsMode::Auto && endpoint.tls != mode {
            return Err(WireError::new(ErrorCode::Config, "DBGW_GatewayTLS conflicts with the tls:// or tcp:// host prefix"));
        }
        endpoint.tls = mode;
    }
    let token = split
        .get("DBGW_GatewayToken")
        .map(|s| s.to_string())
        .or_else(|| std::env::var("DBGATEWAY_TOKEN").ok())
        .filter(|s| !s.is_empty());
    let command_timeout = parse_secs(&split, "DBGW_CommandTimeout")?;
    let connect_timeout = parse_secs(&split, "DBGW_ConnectTimeout")?.unwrap_or(10).max(1);
    let network_timeout = match parse_secs(&split, "DBGW_NetworkTimeout")? {
        Some(t) => t.max(1),
        None => match command_timeout {
            Some(c) if c > 0 => c.saturating_add(60),
            _ => 600,
        },
    };
    let null_policy = match split.get("DBGW_NullPolicy").map(|s| s.trim().to_ascii_lowercase()) {
        None => NullPolicy::Empty,
        Some(s) if s == "empty" => NullPolicy::Empty,
        Some(s) if s == "error" => NullPolicy::Error,
        Some(_) => return Err(WireError::new(ErrorCode::Config, "DBGW_NullPolicy must be empty or error")),
    };
    let fetch_rows = match split.get("DBGW_FetchRows") {
        None => 100,
        Some(v) => v
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=10000).contains(n))
            .ok_or_else(|| WireError::new(ErrorCode::Config, "DBGW_FetchRows must be between 1 and 10000"))?,
    };
    Ok(Options {
        connect: ConnectOptions {
            endpoint,
            tls: TlsSettings {
                ca_file: split.get("DBGW_GatewayCA").map(String::from),
                server_name: split.get("DBGW_GatewayServerName").map(String::from),
                client_cert: split.get("DBGW_ClientCert").map(String::from),
                client_key: split.get("DBGW_ClientKey").map(String::from),
            },
            token,
            connect_timeout: Duration::from_secs(connect_timeout as u64),
            network_timeout: Duration::from_secs(network_timeout as u64),
        },
        open: Open {
            conn_str: split.native.clone(),
            backend,
            login_timeout: parse_secs(&split, "DBGW_LoginTimeout")?,
            command_timeout,
            app_name: split.get("DBGW_AppName").map(String::from),
        },
        null_policy,
        fetch_rows,
    })
}

pub fn client_name() -> String {
    format!("4D DBGateway plugin {} ({}-{})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH)
}

/// `DBGateway_Connect(host; connStr) -> connID`; 0 on failure.
pub fn connect(proc: i32, host: &str, conn_str: &str) -> Handle {
    let r = (|| {
        let o = options(host, conn_str)?;
        let mut t = Transport::connect(&o.connect, &client_name())?;
        let (resp, _) = t.call(&Request::Open(o.open.clone()), vec![])?;
        let opened: OpenResult = match resp.into_result() {
            Ok(r) => r,
            Err(e) => {
                t.close();
                return Err(e);
            }
        };
        let cancel = CancelInfo { opts: o.connect.clone(), session: t.hello.session.clone(), key: t.hello.cancel_key.clone() };
        Ok((
            Conn {
                transport: Some(t),
                remote: opened.conn,
                last_error: None,
                params: BTreeMap::new(),
                sels: HashMap::new(),
                null_policy: o.null_policy,
                fetch_rows: o.fetch_rows,
            },
            cancel,
        ))
    })();
    match r {
        Ok((c, cancel)) => {
            let mut reg = registry();
            let h = reg.alloc();
            reg.conns.insert(h, (Arc::new(Mutex::new(c)), cancel));
            reg.proc_errors.remove(&proc);
            h
        }
        Err(e) => {
            set_proc_error(proc, e.with_operation("connect"));
            0
        }
    }
}

/// `DBGateway_Close(connID)`. Invalidates every selection of the connection.
pub fn close(proc: i32, conn: Handle) {
    let entry = {
        let mut reg = registry();
        let e = reg.conns.remove(&conn);
        if e.is_some() {
            reg.sel_owner.retain(|_, owner| *owner != conn);
        }
        e
    };
    let Some((c, _)) = entry else {
        set_proc_error(proc, invalid_conn(conn).with_operation("close"));
        return;
    };
    let mut g = lock(&c);
    g.sels.clear();
    let remote = g.remote;
    if let Some(mut t) = g.transport.take() {
        if t.is_lost().is_none() {
            let _ = t.call(&Request::Close { conn: remote }, vec![]);
        }
        t.close();
    }
}

/// `DBGateway_ErrorCode(connID)`. With 0 (or an ID that is not a live
/// connection) it reports the calling process's last connection-less error.
pub fn error_code(proc: i32, conn: Handle) -> i32 {
    last_error(proc, conn).map(|e| e.code).unwrap_or(0)
}

pub fn error_string(proc: i32, conn: Handle) -> String {
    last_error(proc, conn).map(|e| e.display_string()).unwrap_or_default()
}

pub fn last_error(proc: i32, conn: Handle) -> Option<WireError> {
    if conn != 0 {
        if let Some(c) = lookup_conn(conn) {
            return lock(&c).last_error.clone();
        }
    }
    registry().proc_errors.get(&proc).cloned()
}

// ---------------------------------------------------------------------------
// Query commands

fn params_then_clear<T>(c: &mut Conn, f: impl FnOnce(&mut Conn, Vec<Param>, Vec<Vec<u8>>) -> Result<T, WireError>) -> Result<T, WireError> {
    let (ps, blobs) = c.params_for_wire();
    let r = f(c, ps, blobs)?;
    // Parameters are consumed by a successful execution only.
    c.params.clear();
    Ok(r)
}

/// `DBGateway_Select(connID; sql) -> selectID`; 0 on failure.
pub fn select(proc: i32, conn: Handle, sql: &str) -> Handle {
    let mut new_sel: Option<Selection> = None;
    let ok = with_conn(proc, conn, false, |c| {
        let remote = c.remote;
        let qr: QueryResult = params_then_clear(c, |c, params, blobs| {
            let (resp, _) = c.call(Request::Query { conn: remote, sql: sql.to_string(), params }, blobs)?;
            resp.into_result()
        })?;
        new_sel = Some(Selection {
            cursor: qr.cursor,
            columns: qr.columns,
            buffer: VecDeque::new(),
            current: None,
            done: false,
        });
        Ok(true)
    });
    if !ok {
        return 0;
    }
    let sel = new_sel.expect("set on success");
    let Some(c) = lookup_conn(conn) else { return 0 };
    let h = {
        let mut reg = registry();
        let h = reg.alloc();
        reg.sel_owner.insert(h, conn);
        h
    };
    lock(&c).sels.insert(h, sel);
    h
}

/// `DBGateway_Execute(connID; sql)`.
pub fn execute(proc: i32, conn: Handle, sql: &str) {
    with_conn(proc, conn, (), |c| {
        let remote = c.remote;
        let _: ExecResult = params_then_clear(c, |c, params, blobs| {
            let (resp, _) = c.call(Request::Exec { conn: remote, sql: sql.to_string(), params }, blobs)?;
            resp.into_result()
        })?;
        Ok(())
    })
}

pub fn field_count(proc: i32, sel: Handle) -> i32 {
    with_sel(proc, sel, 0, |c, s| Ok(c.sel(s)?.columns.len() as i32))
}

fn check_index(s: &Selection, idx: i32) -> Result<usize, WireError> {
    if idx < 0 || idx as usize >= s.columns.len() {
        return Err(WireError::new(
            ErrorCode::FieldIndex,
            format!("field index {} is out of range (0 to {})", idx, s.columns.len() as i64 - 1),
        ));
    }
    Ok(idx as usize)
}

/// `DBGateway_FieldName(selectID; fieldIndex; fieldName)`; zero-based index.
pub fn field_name(proc: i32, sel: Handle, idx: i32) -> String {
    try_field_name(proc, sel, idx).unwrap_or_default()
}

fn wire_to_cvals(row: Vec<Value>, blobs: &mut [Option<Vec<u8>>]) -> Result<Vec<CVal>, WireError> {
    row.into_iter()
        .map(|v| {
            Ok(match v {
                Value::Null => CVal::Null,
                Value::Bool(b) => CVal::Bool(b),
                Value::Int(i) => CVal::Int(i),
                Value::Decimal(s) => CVal::Decimal(s),
                Value::Float(f) => CVal::Float(f),
                Value::Text(s) => CVal::Text(s),
                Value::Date(d) => CVal::Date(d),
                Value::Time(t) => CVal::Time(t),
                Value::Timestamp(t) => CVal::Timestamp(t),
                Value::Binary(i) => CVal::Bytes(
                    blobs
                        .get_mut(i as usize)
                        .and_then(|b| b.take())
                        .ok_or_else(|| WireError::new(ErrorCode::Protocol, "row references a missing blob"))?,
                ),
                Value::Deferred(d) => CVal::Deferred { len: d.len, binary: d.binary },
            })
        })
        .collect()
}

/// `DBGateway_NextRow(selectID) -> 1 | 0`. The first call moves onto the first row.
pub fn next_row(proc: i32, sel: Handle) -> i32 {
    with_sel(proc, sel, 0, |c, sh| {
        let fetch_rows = c.fetch_rows;
        let need_fetch = {
            let s = c.sel(sh)?;
            s.current = None;
            s.buffer.is_empty() && !s.done
        };
        if need_fetch {
            let cursor = c.sel(sh)?.cursor;
            let r = c.call(Request::Fetch { cursor, max_rows: fetch_rows }, vec![]);
            let (resp, blobs) = match r {
                Ok(x) => x,
                Err(e) => {
                    c.sel(sh)?.done = true;
                    return Err(e);
                }
            };
            let fr: FetchResult = match resp.into_result() {
                Ok(f) => f,
                Err(e) => {
                    c.sel(sh)?.done = true;
                    return Err(e);
                }
            };
            let mut blobs: Vec<Option<Vec<u8>>> = blobs.into_iter().map(Some).collect();
            let s = c.sel(sh)?;
            for row in fr.rows {
                s.buffer.push_back(wire_to_cvals(row, &mut blobs)?);
            }
            s.done = fr.done;
        }
        let s = c.sel(sh)?;
        match s.buffer.pop_front() {
            Some(r) => {
                s.current = Some(r);
                Ok(1)
            }
            None => {
                s.done = true;
                Ok(0)
            }
        }
    })
}

/// `DBGateway_CloseSelect(selectID)`.
pub fn close_select(proc: i32, sel: Handle) {
    let owner = {
        let mut reg = registry();
        reg.sel_owner.remove(&sel)
    };
    let Some(conn) = owner else {
        set_proc_error(proc, invalid_sel(sel).with_operation("close_select"));
        return;
    };
    with_conn(proc, conn, (), |c| {
        let s = c.sels.remove(&sel).ok_or_else(|| invalid_sel(sel))?;
        if c.transport.as_ref().map(|t| t.is_lost().is_none()).unwrap_or(false)  {
            let (resp, _) = c.call(Request::CloseCursor { cursor: s.cursor }, vec![])?;
            resp.into_result::<serde_json::Value>()?;
        }
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Field getters

/// Fetch the current value of a field, resolving deferred values.
fn current_value(c: &mut Conn, sh: Handle, idx: i32) -> Result<CVal, WireError> {
    let (cursor, i, v) = {
        let s = c.sel(sh)?;
        let i = check_index(s, idx)?;
        let row = s
            .current
            .as_ref()
            .ok_or_else(|| WireError::new(ErrorCode::NoCurrentRow, "no current row; call DBGateway_NextRow first"))?;
        (s.cursor, i, row[i].clone())
    };
    if let CVal::Deferred { .. } = v {
        let (resp, blobs) = c.call(Request::GetValue { cursor, column: i as u32 }, vec![])?;
        let vr: ValueResult = resp.into_result()?;
        let mut blobs: Vec<Option<Vec<u8>>> = blobs.into_iter().map(Some).collect();
        let mut vals = wire_to_cvals(vec![vr.value], &mut blobs)?;
        let val = vals.pop().unwrap_or(CVal::Null);
        if let Some(row) = c.sel(sh)?.current.as_mut() {
            row[i] = val.clone();
        }
        return Ok(val);
    }
    Ok(v)
}

/// Shared getter skeleton: reads the value, applies the NULL policy and
/// converts. `None` means the call failed (error recorded); the plugin then
/// leaves the caller's variable unchanged.
fn get<T>(proc: i32, sel: Handle, idx: i32, conv: impl FnOnce(&CVal) -> Result<T, WireError>) -> Option<T> {
    with_sel(proc, sel, None, |c, sh| {
        let v = current_value(c, sh, idx)?;
        if v == CVal::Null && c.null_policy == NullPolicy::Error {
            return Err(WireError::new(ErrorCode::NullValue, format!("field {} is NULL", idx)));
        }
        conv(&v).map(Some)
    })
}

pub fn try_get_text(proc: i32, sel: Handle, idx: i32) -> Option<String> {
    get(proc, sel, idx, convert::to_text)
}

pub fn try_get_integer(proc: i32, sel: Handle, idx: i32) -> Option<i16> {
    get(proc, sel, idx, |v| convert::to_int(v, Target::Integer).map(|i| i as i16))
}

pub fn try_get_longint(proc: i32, sel: Handle, idx: i32) -> Option<i32> {
    get(proc, sel, idx, |v| convert::to_int(v, Target::Longint).map(|i| i as i32))
}

pub fn try_get_real(proc: i32, sel: Handle, idx: i32) -> Option<f64> {
    get(proc, sel, idx, convert::to_real)
}

/// Inner `None` = empty 4D date.
pub fn try_get_date(proc: i32, sel: Handle, idx: i32) -> Option<Option<Date>> {
    get(proc, sel, idx, convert::to_date)
}

/// Seconds since midnight.
pub fn try_get_time(proc: i32, sel: Handle, idx: i32) -> Option<i32> {
    get(proc, sel, idx, convert::to_time)
}

pub fn try_get_blob(proc: i32, sel: Handle, idx: i32) -> Option<Vec<u8>> {
    get(proc, sel, idx, |v| convert::to_bytes(v, Target::Blob))
}

pub fn try_get_picture(proc: i32, sel: Handle, idx: i32) -> Option<Vec<u8>> {
    get(proc, sel, idx, |v| convert::to_bytes(v, Target::Picture))
}

pub fn try_field_name(proc: i32, sel: Handle, idx: i32) -> Option<String> {
    with_sel(proc, sel, None, |c, s| {
        let s = c.sel(s)?;
        let i = check_index(s, idx)?;
        Ok(Some(s.columns[i].name.clone()))
    })
}

// Convenience forms returning the empty value on error (used by tests).
pub fn get_text(proc: i32, sel: Handle, idx: i32) -> String {
    try_get_text(proc, sel, idx).unwrap_or_default()
}
pub fn get_integer(proc: i32, sel: Handle, idx: i32) -> i16 {
    try_get_integer(proc, sel, idx).unwrap_or_default()
}
pub fn get_longint(proc: i32, sel: Handle, idx: i32) -> i32 {
    try_get_longint(proc, sel, idx).unwrap_or_default()
}
pub fn get_real(proc: i32, sel: Handle, idx: i32) -> f64 {
    try_get_real(proc, sel, idx).unwrap_or_default()
}
pub fn get_date(proc: i32, sel: Handle, idx: i32) -> Option<Date> {
    try_get_date(proc, sel, idx).flatten()
}
pub fn get_time(proc: i32, sel: Handle, idx: i32) -> i32 {
    try_get_time(proc, sel, idx).unwrap_or_default()
}
pub fn get_blob(proc: i32, sel: Handle, idx: i32) -> Vec<u8> {
    try_get_blob(proc, sel, idx).unwrap_or_default()
}
pub fn get_picture(proc: i32, sel: Handle, idx: i32) -> Vec<u8> {
    try_get_picture(proc, sel, idx).unwrap_or_default()
}

/// Record an argument error: on the connection (or the selection's
/// connection when `is_selection`), or on the process if the handle is unknown.
pub fn record_error(proc: i32, handle: Handle, is_selection: bool, e: WireError) {
    if is_selection {
        with_sel(proc, handle, (), |_, _| Err(e))
    } else if handle != 0 && lookup_conn(handle).is_some() {
        with_conn(proc, handle, (), |_| Err(e))
    } else {
        set_proc_error(proc, e)
    }
}

/// Record an error detected by the plugin layer (e.g. 4D could not decode
/// picture bytes) on the selection's connection.
pub fn set_selection_error(proc: i32, sel: Handle, code: ErrorCode, message: &str) {
    with_sel(proc, sel, (), |_, _| Err(WireError::new(code, message)))
}

// ---------------------------------------------------------------------------
// Parameters

/// `DBGateway_Add*Parameter(connID; tagIndex; value)`. A later call with the
/// same tag replaces the earlier value.
pub fn add_param(proc: i32, conn: Handle, tag: i32, kind: ParamKind, value: ParamValue) {
    with_conn(proc, conn, (), |c| {
        if tag < 1 || tag as u32 > dbgw_protocol::sqltags::MAX_TAG {
            return Err(WireError::new(
                ErrorCode::InvalidArgument,
                format!("parameter tag {} is out of range (1 to {})", tag, dbgw_protocol::sqltags::MAX_TAG),
            ));
        }
        c.params.insert(tag as u32, (kind, value));
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Extras (not legacy commands)

/// Cancel the request currently running on `conn` from another thread.
pub fn cancel(conn: Handle) -> Result<bool, WireError> {
    let info = registry().conns.get(&conn).map(|(_, i)| i.clone()).ok_or_else(|| invalid_conn(conn))?;
    let mut t = Transport::connect(&info.opts, &client_name())?;
    let (resp, _) = t.call(&Request::Cancel { session: info.session, key: info.key }, vec![])?;
    let v: serde_json::Value = resp.into_result()?;
    Ok(v.get("cancelled").and_then(|b| b.as_bool()).unwrap_or(false))
}

/// Forget the per-process error of a 4D process that ended.
pub fn process_ended(proc: i32) {
    registry().proc_errors.remove(&proc);
}

/// Close every connection (plugin unload).
pub fn shutdown() {
    let all: Vec<Handle> = registry().conns.keys().copied().collect();
    for h in all {
        close(0, h);
    }
    registry().proc_errors.clear();
}

pub fn open_connection_count() -> usize {
    registry().conns.len()
}
