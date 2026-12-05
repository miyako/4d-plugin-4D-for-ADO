//! ODBC backend (Windows, macOS; Linux for development and CI).

pub mod ffi;

use super::{Backend, BoundParam, Canceller, Cell, Connection, Cursor, FetchLimits, OpenSpec};
use dbgw_protocol::messages::{Capabilities, Column, ParamKind};
use dbgw_protocol::value::{Date, Time, Timestamp};
use dbgw_protocol::{ErrorCode, WireError};
use ffi::*;
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock};

const NAME: &str = "odbc";
const TEXT_CHUNK: usize = 64 * 1024;
const BIN_CHUNK: usize = 64 * 1024;

// SQL Server specific type codes that need special handling.
const SQL_SS_VARIANT: i16 = -150;
const SQL_SS_UDT: i16 = -151;
const SQL_SS_XML: i16 = -152;
const SQL_SS_TIME2: i16 = -154;
const SQL_SS_TIMESTAMPOFFSET: i16 = -155;

pub struct Env {
    pub api: Api,
    henv: SQLHENV,
    pub width: WideWidth,
    pub library: String,
}

// SAFETY: ODBC environment handles are documented as thread-safe; the driver
// manager serializes access internally.
unsafe impl Send for Env {}
unsafe impl Sync for Env {}

impl Drop for Env {
    fn drop(&mut self) {
        unsafe {
            (self.api.SQLFreeHandle)(SQL_HANDLE_ENV, self.henv);
        }
    }
}

impl Env {
    fn load(candidates: &[String]) -> Result<Env, String> {
        let mut errors = Vec::new();
        for path in candidates {
            // SAFETY: loading a system ODBC driver manager library.
            let lib = match unsafe { libloading::Library::new(path) } {
                Ok(l) => l,
                Err(e) => {
                    errors.push(format!("{}: {}", path, e));
                    continue;
                }
            };
            let api = match unsafe { Api::load(lib) } {
                Ok(a) => a,
                Err(e) => {
                    errors.push(format!("{}: {}", path, e));
                    continue;
                }
            };
            let mut henv: SQLHENV = ptr::null_mut();
            let r = unsafe { (api.SQLAllocHandle)(SQL_HANDLE_ENV, ptr::null_mut(), &mut henv) };
            if !succeeded(r) {
                errors.push(format!("{}: SQLAllocHandle(ENV) failed ({})", path, r));
                continue;
            }
            let r = unsafe { (api.SQLSetEnvAttr)(henv, SQL_ATTR_ODBC_VERSION, SQL_OV_ODBC3 as SQLPOINTER, 0) };
            if !succeeded(r) {
                unsafe { (api.SQLFreeHandle)(SQL_HANDLE_ENV, henv) };
                errors.push(format!("{}: cannot select ODBC 3 behaviour", path));
                continue;
            }
            return Ok(Env { api, henv, width: width_for_library(path), library: path.clone() });
        }
        Err(format!(
            "no usable ODBC driver manager found (tried: {}). Install unixODBC (macOS: `brew install unixodbc`) or set [odbc] driver_manager in the gateway configuration",
            errors.join("; ")
        ))
    }

    /// Collect diagnostic records for a handle into a structured error.
    pub fn diag(&self, htype: SQLSMALLINT, h: SQLHANDLE, op: &str, default_code: ErrorCode) -> WireError {
        let w = self.width.bytes();
        let mut messages = Vec::new();
        let mut first_state: Option<String> = None;
        let mut first_native: Option<i64> = None;
        for rec in 1..=16i16 {
            let mut state = vec![0u8; 6 * w];
            let mut native: SQLINTEGER = 0;
            let mut msg = vec![0u8; 2048 * w];
            let mut len: SQLSMALLINT = 0;
            let r = unsafe {
                (self.api.SQLGetDiagRecW)(
                    htype,
                    h,
                    rec,
                    state.as_mut_ptr() as SQLWCHARPTR,
                    &mut native,
                    msg.as_mut_ptr() as SQLWCHARPTR,
                    2048,
                    &mut len,
                )
            };
            if !succeeded(r) {
                break;
            }
            let st = self.width.decode(&state[..5 * w]).unwrap_or_default();
            let len = (len.max(0) as usize).min(2047);
            let m = self.width.decode(&msg[..len * w]).unwrap_or_else(|_| "<undecodable diagnostic>".into());
            if first_state.is_none() {
                first_state = Some(st.clone());
                first_native = Some(native as i64);
            }
            messages.push(format!("[{}] {}", st, m.trim_end()));
        }
        let state = first_state.clone().unwrap_or_default();
        let code = match state.as_str() {
            "HYT00" | "HYT01" => ErrorCode::Timeout,
            "HY008" => ErrorCode::Cancelled,
            s if s.starts_with("08") && default_code != ErrorCode::BackendConnect => ErrorCode::ConnectionLost,
            "IM002" | "IM003" | "IM014" => ErrorCode::BackendConnect,
            _ => default_code,
        };
        let mut message = if messages.is_empty() {
            format!("{} failed with no diagnostic records", op)
        } else {
            messages.join(" | ")
        };
        if state == "IM014" || message.to_ascii_lowercase().contains("architecture mismatch") {
            message.push_str(" (the gateway is a 64-bit process and can only load 64-bit ODBC drivers)");
        }
        let mut e = WireError::new(code, message).with_backend(NAME).with_operation(op);
        e.sqlstate = first_state;
        e.native_code = first_native;
        e.retryable = matches!(code, ErrorCode::Timeout) || state.starts_with("40");
        e
    }

    fn get_info_string(&self, hdbc: SQLHDBC, info: SQLUSMALLINT) -> Option<String> {
        let w = self.width.bytes();
        let mut buf = vec![0u8; 512 * w];
        let mut len: SQLSMALLINT = 0;
        let r = unsafe {
            (self.api.SQLGetInfoW)(hdbc, info, buf.as_mut_ptr() as SQLPOINTER, buf.len() as SQLSMALLINT, &mut len)
        };
        if !succeeded(r) {
            return None;
        }
        let bytes = (len.max(0) as usize).min(buf.len() - w);
        self.width.decode(&buf[..bytes - bytes % w]).ok()
    }

    fn get_info_u16(&self, hdbc: SQLHDBC, info: SQLUSMALLINT) -> Option<u16> {
        let mut v: u16 = 0;
        let r = unsafe { (self.api.SQLGetInfoW)(hdbc, info, &mut v as *mut u16 as SQLPOINTER, 2, ptr::null_mut()) };
        if succeeded(r) {
            Some(v)
        } else {
            None
        }
    }

    fn list(&self, drivers: bool) -> Result<Vec<(String, String)>, WireError> {
        let w = self.width.bytes();
        let mut out = Vec::new();
        let mut dir = SQL_FETCH_FIRST;
        loop {
            let mut a = vec![0u8; 512 * w];
            let mut b = vec![0u8; 2048 * w];
            let mut la: SQLSMALLINT = 0;
            let mut lb: SQLSMALLINT = 0;
            let f = if drivers { self.api.SQLDriversW } else { self.api.SQLDataSourcesW };
            let r = unsafe {
                f(
                    self.henv,
                    dir,
                    a.as_mut_ptr() as SQLWCHARPTR,
                    512,
                    &mut la,
                    b.as_mut_ptr() as SQLWCHARPTR,
                    2048,
                    &mut lb,
                )
            };
            if r == SQL_NO_DATA {
                break;
            }
            if !succeeded(r) {
                return Err(self.diag(SQL_HANDLE_ENV, self.henv, "list", ErrorCode::Backend));
            }
            let la = (la.max(0) as usize).min(511);
            let lb = (lb.max(0) as usize).min(2047);
            // SQLDrivers attributes are NUL-separated key=value pairs.
            let attrs = self.width.decode(&b[..lb * w]).unwrap_or_default().replace('\0', ";");
            out.push((self.width.decode(&a[..la * w]).unwrap_or_default(), attrs));
            dir = SQL_FETCH_NEXT;
        }
        Ok(out)
    }
}

pub struct OdbcBackend {
    library: Option<String>,
    env: OnceLock<Result<Arc<Env>, String>>,
}

impl OdbcBackend {
    pub fn new(library: Option<String>) -> Self {
        OdbcBackend { library: library.filter(|s| !s.is_empty()), env: OnceLock::new() }
    }

    pub fn env(&self) -> Result<Arc<Env>, WireError> {
        self.env
            .get_or_init(|| {
                let candidates = match &self.library {
                    Some(l) => vec![l.clone()],
                    None => default_library_candidates(),
                };
                Env::load(&candidates).map(Arc::new)
            })
            .clone()
            .map_err(|m| WireError::new(ErrorCode::BackendUnavailable, m).with_backend(NAME))
    }

    pub fn drivers(&self) -> Result<Vec<(String, String)>, WireError> {
        self.env()?.list(true)
    }

    pub fn data_sources(&self) -> Result<Vec<(String, String)>, WireError> {
        self.env()?.list(false)
    }
}

impl Backend for OdbcBackend {
    fn name(&self) -> &'static str {
        NAME
    }

    fn check_available(&self) -> Result<String, WireError> {
        let env = self.env()?;
        Ok(format!(
            "driver manager {} (SQLWCHAR {} bytes)",
            env.library,
            env.width.bytes()
        ))
    }

    fn connect(&self, spec: &OpenSpec) -> Result<Box<dyn Connection>, WireError> {
        let env = self.env()?;
        let mut hdbc: SQLHDBC = ptr::null_mut();
        let r = unsafe { (env.api.SQLAllocHandle)(SQL_HANDLE_DBC, env.henv, &mut hdbc) };
        if !succeeded(r) {
            return Err(env.diag(SQL_HANDLE_ENV, env.henv, "connect", ErrorCode::BackendConnect));
        }
        let mut dbc = Dbc { env: env.clone(), hdbc, connected: false };
        if let Some(t) = spec.login_timeout {
            unsafe {
                (env.api.SQLSetConnectAttrW)(hdbc, SQL_ATTR_LOGIN_TIMEOUT, t as usize as SQLPOINTER, SQL_IS_UINTEGER);
            }
        }
        let (cs, n) = env.width.encode(&spec.conn_str);
        if n > i16::MAX as usize {
            return Err(WireError::new(ErrorCode::InvalidArgument, "connection string too long").with_backend(NAME));
        }
        let r = unsafe {
            (env.api.SQLDriverConnectW)(
                hdbc,
                ptr::null_mut(),
                cs.as_ptr() as SQLWCHARPTR,
                n as SQLSMALLINT,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                SQL_DRIVER_NOPROMPT,
            )
        };
        if !succeeded(r) {
            return Err(env.diag(SQL_HANDLE_DBC, hdbc, "connect", ErrorCode::BackendConnect));
        }
        dbc.connected = true;
        let max_conc = env.get_info_u16(hdbc, SQL_MAX_CONCURRENT_ACTIVITIES).unwrap_or(1);
        let txn = env.get_info_u16(hdbc, SQL_TXN_CAPABLE).unwrap_or(0);
        let dbms = env.get_info_string(hdbc, SQL_DBMS_NAME);
        let driver = env.get_info_string(hdbc, SQL_DRIVER_NAME);
        let caps = Capabilities {
            prepared_parameters: true,
            multiple_active_cursors: max_conc != 1,
            cancellation: true,
            transactions: txn != 0,
            long_text: true,
            binary_large_objects: true,
            column_metadata: true,
            unicode: true,
            server_side_cursors: true,
            chunked_large_values: true,
        };
        let dbc = Arc::new(dbc);
        Ok(Box::new(OdbcConnection {
            active: Arc::new(ActiveStmt { env: env.clone(), slot: Mutex::new(None) }),
            dbc,
            caps,
            dbms,
            driver,
        }))
    }
}

struct Dbc {
    env: Arc<Env>,
    hdbc: SQLHDBC,
    connected: bool,
}

// SAFETY: the connection handle is used by one session thread at a time;
// SQLCancel on its statements from another thread is permitted by ODBC.
unsafe impl Send for Dbc {}
unsafe impl Sync for Dbc {}

impl Drop for Dbc {
    fn drop(&mut self) {
        unsafe {
            if self.connected {
                (self.env.api.SQLDisconnect)(self.hdbc);
            }
            (self.env.api.SQLFreeHandle)(SQL_HANDLE_DBC, self.hdbc);
        }
    }
}

struct Stmt {
    dbc: Arc<Dbc>,
    h: SQLHSTMT,
}

unsafe impl Send for Stmt {}

impl Drop for Stmt {
    fn drop(&mut self) {
        unsafe {
            (self.dbc.env.api.SQLFreeHandle)(SQL_HANDLE_STMT, self.h);
        }
    }
}

impl Stmt {
    fn api(&self) -> &Api {
        &self.dbc.env.api
    }
    fn err(&self, op: &str) -> WireError {
        self.dbc.env.diag(SQL_HANDLE_STMT, self.h, op, ErrorCode::Backend)
    }
}

struct ActiveStmt {
    env: Arc<Env>,
    slot: Mutex<Option<usize>>,
}

impl Canceller for ActiveStmt {
    fn cancel(&self) -> bool {
        let g = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(h) = *g {
            let r = unsafe { (self.env.api.SQLCancel)(h as SQLHSTMT) };
            succeeded(r)
        } else {
            false
        }
    }
}

impl ActiveStmt {
    fn set(&self, h: Option<SQLHSTMT>) {
        *self.slot.lock().unwrap_or_else(|p| p.into_inner()) = h.map(|p| p as usize);
    }
}

pub struct OdbcConnection {
    // Field order matters: statements reference `dbc`.
    active: Arc<ActiveStmt>,
    dbc: Arc<Dbc>,
    caps: Capabilities,
    dbms: Option<String>,
    driver: Option<String>,
}

/// Parameter buffer kept alive until SQLExecute returns.
struct ParamBuf {
    data: Vec<u8>,
    ind: SQLLEN,
}

fn sql_type_for(kind: ParamKind) -> (SQLSMALLINT, SQLSMALLINT) {
    match kind {
        ParamKind::String | ParamKind::Text => (SQL_C_WCHAR, SQL_WVARCHAR),
        ParamKind::Integer => (SQL_C_SSHORT, SQL_SMALLINT),
        ParamKind::Longint => (SQL_C_SLONG, SQL_INTEGER),
        ParamKind::Real => (SQL_C_DOUBLE, SQL_DOUBLE),
        ParamKind::Date => (SQL_C_TYPE_DATE, SQL_TYPE_DATE),
        ParamKind::Picture | ParamKind::Blob => (SQL_C_BINARY, SQL_VARBINARY),
    }
}

fn param_error(p: &BoundParam, what: &str) -> WireError {
    WireError::new(
        ErrorCode::Conversion,
        format!("parameter %{} ({:?}): {}", p.tag, p.kind, what),
    )
    .with_backend(NAME)
}

impl OdbcConnection {
    fn alloc_stmt(&self, timeout: Option<u32>) -> Result<Stmt, WireError> {
        let env = &self.dbc.env;
        let mut h: SQLHSTMT = ptr::null_mut();
        let r = unsafe { (env.api.SQLAllocHandle)(SQL_HANDLE_STMT, self.dbc.hdbc, &mut h) };
        if !succeeded(r) {
            return Err(env.diag(SQL_HANDLE_DBC, self.dbc.hdbc, "allocate statement", ErrorCode::Backend));
        }
        let st = Stmt { dbc: self.dbc.clone(), h };
        if let Some(t) = timeout {
            // Not every driver supports query timeouts; failure is not fatal.
            unsafe {
                (env.api.SQLSetStmtAttrW)(h, SQL_ATTR_QUERY_TIMEOUT, t as usize as SQLPOINTER, SQL_IS_UINTEGER);
            }
        }
        Ok(st)
    }

    fn execute(&self, sql: &str, params: &[BoundParam], timeout: Option<u32>, op: &str) -> Result<Stmt, WireError> {
        let st = self.alloc_stmt(timeout)?;
        let width = self.dbc.env.width;
        let (wsql, n) = width.encode(sql);
        if n > i32::MAX as usize {
            return Err(WireError::new(ErrorCode::LimitExceeded, "SQL text too long"));
        }
        let r;
        if params.is_empty() {
            self.active.set(Some(st.h));
            r = unsafe { (st.api().SQLExecDirectW)(st.h, wsql.as_ptr() as SQLWCHARPTR, n as SQLINTEGER) };
            self.active.set(None);
        } else {
            let pr = unsafe { (st.api().SQLPrepareW)(st.h, wsql.as_ptr() as SQLWCHARPTR, n as SQLINTEGER) };
            if !succeeded(pr) {
                return Err(st.err(op));
            }
            let mut bufs: Vec<Box<ParamBuf>> = Vec::with_capacity(params.len());
            for (i, p) in params.iter().enumerate() {
                let (ctype, mut stype) = sql_type_for(p.kind);
                let mut col_size: SQLULEN;
                let digits: SQLSMALLINT = 0;
                let mut b = Box::new(ParamBuf { data: Vec::new(), ind: 0 });
                match (&p.cell, p.kind) {
                    (Cell::Null, _) => {
                        b.ind = SQL_NULL_DATA;
                        col_size = 1;
                        if p.kind == ParamKind::Date {
                            col_size = 10;
                        }
                    }
                    (Cell::Text(s), ParamKind::String | ParamKind::Text) => {
                        let (mut enc, chars) = width.encode(s);
                        enc.truncate(chars * width.bytes());
                        b.ind = enc.len() as SQLLEN;
                        col_size = chars.max(1) as SQLULEN;
                        if chars > 4000 {
                            stype = SQL_WLONGVARCHAR;
                        }
                        b.data = enc;
                    }
                    (Cell::Int(v), ParamKind::Integer) => {
                        let v = i16::try_from(*v).map_err(|_| param_error(p, "value out of Integer range"))?;
                        b.data = v.to_ne_bytes().to_vec();
                        b.ind = 2;
                        col_size = 5;
                    }
                    (Cell::Int(v), ParamKind::Longint) => {
                        let v = i32::try_from(*v).map_err(|_| param_error(p, "value out of Longint range"))?;
                        b.data = v.to_ne_bytes().to_vec();
                        b.ind = 4;
                        col_size = 10;
                    }
                    (Cell::Float(v), ParamKind::Real) => {
                        b.data = v.to_ne_bytes().to_vec();
                        b.ind = 8;
                        col_size = 15;
                    }
                    (Cell::Date(d), ParamKind::Date) => {
                        let ds = SQL_DATE_STRUCT { year: d.0 as i16, month: d.1 as u16, day: d.2 as u16 };
                        let bytes = unsafe {
                            std::slice::from_raw_parts(
                                &ds as *const SQL_DATE_STRUCT as *const u8,
                                std::mem::size_of::<SQL_DATE_STRUCT>(),
                            )
                        };
                        b.data = bytes.to_vec();
                        b.ind = b.data.len() as SQLLEN;
                        col_size = 10;
                    }
                    (Cell::Bytes(bytes), ParamKind::Blob | ParamKind::Picture) => {
                        b.data = bytes.clone();
                        b.ind = bytes.len() as SQLLEN;
                        col_size = bytes.len().max(1) as SQLULEN;
                        if bytes.len() > 8000 {
                            stype = SQL_LONGVARBINARY;
                        }
                    }
                    _ => return Err(param_error(p, &format!("value of type {:?} is not valid for this parameter kind", p.cell))),
                }
                if b.data.is_empty() {
                    // Never pass a dangling pointer, even for zero-length values.
                    b.data.reserve(1);
                }
                let r = unsafe {
                    (st.api().SQLBindParameter)(
                        st.h,
                        (i + 1) as SQLUSMALLINT,
                        SQL_PARAM_INPUT,
                        ctype,
                        stype,
                        col_size,
                        digits,
                        b.data.as_mut_ptr() as SQLPOINTER,
                        b.data.len() as SQLLEN,
                        &mut b.ind,
                    )
                };
                if !succeeded(r) {
                    return Err(st.err("bind parameter"));
                }
                bufs.push(b);
            }
            self.active.set(Some(st.h));
            r = unsafe { (st.api().SQLExecute)(st.h) };
            self.active.set(None);
            // Unbind before the buffers are dropped.
            unsafe { (st.api().SQLFreeStmt)(st.h, SQL_RESET_PARAMS) };
            drop(bufs);
        }
        match r {
            SQL_SUCCESS | SQL_SUCCESS_WITH_INFO | SQL_NO_DATA => Ok(st),
            SQL_NEED_DATA => Err(WireError::new(ErrorCode::Internal, "driver requested data-at-execution").with_backend(NAME)),
            _ => Err(st.err(op)),
        }
    }
}

impl Connection for OdbcConnection {
    fn capabilities(&self) -> Capabilities {
        self.caps.clone()
    }

    fn dbms_name(&self) -> Option<String> {
        self.dbms.clone()
    }

    fn driver_name(&self) -> Option<String> {
        self.driver.clone()
    }

    fn query(
        &mut self,
        sql: &str,
        params: &[BoundParam],
        timeout: Option<u32>,
        limits: FetchLimits,
    ) -> Result<Box<dyn Cursor>, WireError> {
        let st = self.execute(sql, params, timeout, "query")?;
        let mut ncols: SQLSMALLINT = 0;
        let r = unsafe { (st.api().SQLNumResultCols)(st.h, &mut ncols) };
        if !succeeded(r) {
            return Err(st.err("query"));
        }
        let width = self.dbc.env.width;
        let w = width.bytes();
        let mut columns = Vec::with_capacity(ncols.max(0) as usize);
        let mut kinds = Vec::with_capacity(ncols.max(0) as usize);
        for c in 1..=ncols.max(0) as u16 {
            let mut name = vec![0u8; 1024 * w];
            let mut name_len: SQLSMALLINT = 0;
            let mut dtype: SQLSMALLINT = 0;
            let mut size: SQLULEN = 0;
            let mut digits: SQLSMALLINT = 0;
            let mut nullable: SQLSMALLINT = 0;
            let r = unsafe {
                (st.api().SQLDescribeColW)(
                    st.h,
                    c,
                    name.as_mut_ptr() as SQLWCHARPTR,
                    1024,
                    &mut name_len,
                    &mut dtype,
                    &mut size,
                    &mut digits,
                    &mut nullable,
                )
            };
            if !succeeded(r) {
                return Err(st.err("describe column"));
            }
            let name_len = (name_len.max(0) as usize).min(1023);
            let name = width
                .decode(&name[..name_len * w])
                .map_err(|m| WireError::new(ErrorCode::Conversion, m).with_backend(NAME))?;
            let mut unsigned: SQLLEN = 0;
            if dtype == SQL_BIGINT {
                unsafe {
                    (st.api().SQLColAttributeW)(st.h, c, SQL_DESC_UNSIGNED, ptr::null_mut(), 0, ptr::null_mut(), &mut unsigned);
                }
            }
            let mut tname = vec![0u8; 256 * w];
            let mut tlen: SQLSMALLINT = 0;
            let tr = unsafe {
                (st.api().SQLColAttributeW)(
                    st.h,
                    c,
                    SQL_DESC_TYPE_NAME,
                    tname.as_mut_ptr() as SQLPOINTER,
                    tname.len() as SQLSMALLINT,
                    &mut tlen,
                    ptr::null_mut(),
                )
            };
            let type_name = if succeeded(tr) {
                let b = (tlen.max(0) as usize).min(tname.len() - w);
                width.decode(&tname[..b - b % w]).ok().filter(|s| !s.is_empty())
            } else {
                None
            };
            let kind = classify(dtype, unsigned != 0);
            columns.push(Column {
                name,
                family: kind.family().to_string(),
                native_type: dtype as i32,
                type_name,
                size: size as u64,
                scale: digits,
                nullable: match nullable {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                },
            });
            kinds.push(kind);
        }
        Ok(Box::new(OdbcCursor { st, columns, kinds, done: ncols <= 0, limits, width }))
    }

    fn exec(&mut self, sql: &str, params: &[BoundParam], timeout: Option<u32>) -> Result<Option<i64>, WireError> {
        let st = self.execute(sql, params, timeout, "exec")?;
        let mut n: SQLLEN = -1;
        let r = unsafe { (st.api().SQLRowCount)(st.h, &mut n) };
        // Drain any further results so that batches complete.
        unsafe {
            while succeeded((st.api().SQLMoreResults)(st.h)) {}
        }
        Ok(if succeeded(r) && n >= 0 { Some(n as i64) } else { None })
    }

    fn canceller(&self) -> Option<Arc<dyn Canceller>> {
        Some(self.active.clone())
    }

    fn reset(&mut self) -> Result<(), WireError> {
        let env = &self.dbc.env;
        unsafe {
            (env.api.SQLEndTran)(SQL_HANDLE_DBC, self.dbc.hdbc, SQL_ROLLBACK);
            let r = (env.api.SQLSetConnectAttrW)(
                self.dbc.hdbc,
                SQL_ATTR_AUTOCOMMIT,
                SQL_AUTOCOMMIT_ON as SQLPOINTER,
                SQL_IS_UINTEGER,
            );
            if !succeeded(r) {
                return Err(env.diag(SQL_HANDLE_DBC, self.dbc.hdbc, "reset", ErrorCode::Backend));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Int,
    DecimalText,
    Float,
    Bool,
    Date,
    TimeText,
    Timestamp,
    Binary,
}

impl Kind {
    fn family(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Int => "int",
            Kind::DecimalText => "decimal",
            Kind::Float => "float",
            Kind::Bool => "bool",
            Kind::Date => "date",
            Kind::TimeText => "time",
            Kind::Timestamp => "timestamp",
            Kind::Binary => "binary",
        }
    }
}

fn classify(t: SQLSMALLINT, unsigned: bool) -> Kind {
    match t {
        SQL_TINYINT | SQL_SMALLINT | SQL_INTEGER => Kind::Int,
        SQL_BIGINT => {
            if unsigned {
                Kind::DecimalText
            } else {
                Kind::Int
            }
        }
        SQL_DECIMAL | SQL_NUMERIC => Kind::DecimalText,
        SQL_REAL | SQL_FLOAT | SQL_DOUBLE => Kind::Float,
        SQL_BIT => Kind::Bool,
        SQL_TYPE_DATE | SQL_DATETIME => Kind::Date,
        // Times are read as text so that fractional seconds survive
        // (SQL_TIME_STRUCT has none); unparseable text stays text.
        SQL_TYPE_TIME | SQL_TIME_V2 | SQL_SS_TIME2 => Kind::TimeText,
        SQL_TYPE_TIMESTAMP | SQL_TIMESTAMP_V2 => Kind::Timestamp,
        SQL_BINARY | SQL_VARBINARY | SQL_LONGVARBINARY | SQL_SS_UDT => Kind::Binary,
        // Text, GUID, XML, sql_variant, datetimeoffset and unknown types are
        // retrieved as Unicode text.
        SQL_SS_XML | SQL_SS_VARIANT | SQL_SS_TIMESTAMPOFFSET => Kind::Text,
        _ => Kind::Text,
    }
}

/// Parse `HH:MM:SS[.fffffffff]`.
pub fn parse_time_text(s: &str) -> Option<Time> {
    let s = s.trim();
    let (hms, frac) = match s.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let mut it = hms.split(':');
    let h: u8 = it.next()?.parse().ok()?;
    let m: u8 = it.next()?.parse().ok()?;
    let sec: u8 = it.next()?.parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    let ns = match frac {
        Some(f) if !f.is_empty() && f.len() <= 9 && f.bytes().all(|b| b.is_ascii_digit()) => {
            let mut v: u32 = f.parse().ok()?;
            for _ in f.len()..9 {
                v *= 10;
            }
            v
        }
        Some(_) => return None,
        None => 0,
    };
    let t = Time(h, m, sec, ns);
    if dbgw_protocol::value::is_valid_time(&t) {
        Some(t)
    } else {
        None
    }
}

struct OdbcCursor {
    st: Stmt,
    columns: Vec<Column>,
    kinds: Vec<Kind>,
    done: bool,
    limits: FetchLimits,
    width: WideWidth,
}

impl OdbcCursor {
    fn get_fixed<T: Default>(&self, col: u16, ctype: SQLSMALLINT) -> Result<Option<T>, WireError> {
        let mut v = T::default();
        let mut ind: SQLLEN = 0;
        let r = unsafe {
            (self.st.api().SQLGetData)(
                self.st.h,
                col,
                ctype,
                &mut v as *mut T as SQLPOINTER,
                std::mem::size_of::<T>() as SQLLEN,
                &mut ind,
            )
        };
        if !succeeded(r) {
            return Err(self.st.err("get data"));
        }
        if ind == SQL_NULL_DATA {
            Ok(None)
        } else {
            Ok(Some(v))
        }
    }

    /// Chunked SQLGetData for variable-length data. `term` is the size of the
    /// terminator the driver appends to each chunk (wide NUL for text, 0 for binary).
    fn get_var(&self, col: u16, ctype: SQLSMALLINT, chunk: usize, term: usize) -> Result<Option<Vec<u8>>, WireError> {
        let mut out: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; chunk + term];
        let mut first = true;
        loop {
            let mut ind: SQLLEN = 0;
            let r = unsafe {
                (self.st.api().SQLGetData)(
                    self.st.h,
                    col,
                    ctype,
                    buf.as_mut_ptr() as SQLPOINTER,
                    buf.len() as SQLLEN,
                    &mut ind,
                )
            };
            if r == SQL_NO_DATA {
                break;
            }
            if !succeeded(r) {
                return Err(self.st.err("get data"));
            }
            if ind == SQL_NULL_DATA {
                return Ok(if first { None } else { Some(out) });
            }
            first = false;
            let avail = buf.len() - term;
            let take = if ind == SQL_NO_TOTAL || ind as usize > avail { avail } else { ind as usize };
            let take = take - take % term.max(1);
            if out.len() + take > self.limits.max_cell_bytes {
                return Err(WireError::new(
                    ErrorCode::LimitExceeded,
                    format!(
                        "value of column {} exceeds the per-cell limit of {} bytes",
                        col, self.limits.max_cell_bytes
                    ),
                )
                .with_backend(NAME));
            }
            out.extend_from_slice(&buf[..take]);
            if r == SQL_SUCCESS || (ind != SQL_NO_TOTAL && (ind as usize) <= avail) {
                break;
            }
        }
        Ok(Some(out))
    }

    fn get_text(&self, col: u16) -> Result<Option<String>, WireError> {
        let w = self.width.bytes();
        match self.get_var(col, SQL_C_WCHAR, TEXT_CHUNK - TEXT_CHUNK % w, w)? {
            None => Ok(None),
            Some(b) => self
                .width
                .decode(&b)
                .map(Some)
                .map_err(|m| WireError::new(ErrorCode::Conversion, format!("column {}: {}", col, m)).with_backend(NAME)),
        }
    }

    fn read_cell(&self, col: u16, kind: Kind) -> Result<Cell, WireError> {
        Ok(match kind {
            Kind::Text => self.get_text(col)?.map(Cell::Text).unwrap_or(Cell::Null),
            Kind::DecimalText => self
                .get_text(col)?
                .map(|s| Cell::Decimal(s.trim().to_string()))
                .unwrap_or(Cell::Null),
            Kind::TimeText => match self.get_text(col)? {
                None => Cell::Null,
                Some(s) => parse_time_text(&s).map(Cell::Time).unwrap_or(Cell::Text(s)),
            },
            Kind::Int => self.get_fixed::<i64>(col, SQL_C_SBIGINT)?.map(Cell::Int).unwrap_or(Cell::Null),
            Kind::Float => self.get_fixed::<f64>(col, SQL_C_DOUBLE)?.map(Cell::Float).unwrap_or(Cell::Null),
            Kind::Bool => self.get_fixed::<u8>(col, SQL_C_BIT)?.map(|b| Cell::Bool(b != 0)).unwrap_or(Cell::Null),
            Kind::Date => self
                .get_fixed::<SQL_DATE_STRUCT>(col, SQL_C_TYPE_DATE)?
                .map(|d| Cell::Date(Date(d.year as i32, d.month as u8, d.day as u8)))
                .unwrap_or(Cell::Null),
            Kind::Timestamp => self
                .get_fixed::<SQL_TIMESTAMP_STRUCT>(col, SQL_C_TYPE_TIMESTAMP)?
                .map(|t| {
                    Cell::Timestamp(Timestamp(
                        t.year as i32,
                        t.month as u8,
                        t.day as u8,
                        t.hour as u8,
                        t.minute as u8,
                        t.second as u8,
                        t.fraction,
                    ))
                })
                .unwrap_or(Cell::Null),
            Kind::Binary => self.get_var(col, SQL_C_BINARY, BIN_CHUNK, 0)?.map(Cell::Bytes).unwrap_or(Cell::Null),
        })
    }
}

impl Cursor for OdbcCursor {
    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn next_row(&mut self) -> Result<Option<Vec<Cell>>, WireError> {
        if self.done {
            return Ok(None);
        }
        let r = unsafe { (self.st.api().SQLFetch)(self.st.h) };
        if r == SQL_NO_DATA {
            self.done = true;
            unsafe { (self.st.api().SQLFreeStmt)(self.st.h, SQL_CLOSE) };
            return Ok(None);
        }
        if !succeeded(r) {
            self.done = true;
            return Err(self.st.err("fetch"));
        }
        let mut row = Vec::with_capacity(self.kinds.len());
        for (i, k) in self.kinds.iter().enumerate() {
            row.push(self.read_cell((i + 1) as u16, *k)?);
        }
        Ok(Some(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_text() {
        assert_eq!(parse_time_text("13:45:30"), Some(Time(13, 45, 30, 0)));
        assert_eq!(parse_time_text("13:45:30.1234567"), Some(Time(13, 45, 30, 123_456_700)));
        assert_eq!(parse_time_text("24:00:00"), None);
        assert_eq!(parse_time_text("1:2"), None);
        assert_eq!(parse_time_text("01:02:03.x"), None);
    }

    #[test]
    fn classification() {
        assert_eq!(classify(SQL_BIGINT, true), Kind::DecimalText);
        assert_eq!(classify(SQL_BIGINT, false), Kind::Int);
        assert_eq!(classify(SQL_WLONGVARCHAR, false), Kind::Text);
        assert_eq!(classify(SQL_LONGVARBINARY, false), Kind::Binary);
        assert_eq!(classify(SQL_NUMERIC, false), Kind::DecimalText);
    }
}
