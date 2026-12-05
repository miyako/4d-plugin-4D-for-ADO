//! ADO and OLE DB backends (Windows only).
//!
//! Both are thin wrappers over the C++ COM bridge in
//! `native/windows-com-bridge` (see `dbgw_com.h` for the contract). The
//! bridge owns one worker thread per connection, so the handles below may be
//! used from any gateway thread.

use super::{Backend, BoundParam, Canceller, Cell, Connection, Cursor, FetchLimits, OpenSpec};
use dbgw_protocol::messages::{Capabilities, Column, ParamKind};
use dbgw_protocol::value::{Date, Time, Timestamp};
use dbgw_protocol::{ErrorCode, WireError};
use std::ffi::c_void;
use std::ptr;
use std::sync::Arc;

mod ffi {
    use std::ffi::c_void;

    pub const ADO: i32 = 1;
    pub const OLEDB: i32 = 2;

    #[repr(C)]
    pub struct DbgwComError {
        pub code: i32,
        pub message: *mut u16,
        pub message_len: i32,
        pub sqlstate: *mut u16,
        pub sqlstate_len: i32,
        pub native: i64,
        pub has_native: i32,
    }

    impl Default for DbgwComError {
        fn default() -> Self {
            DbgwComError {
                code: 0,
                message: std::ptr::null_mut(),
                message_len: 0,
                sqlstate: std::ptr::null_mut(),
                sqlstate_len: 0,
                native: 0,
                has_native: 0,
            }
        }
    }

    pub const CELL_NULL: i32 = 0;
    pub const CELL_BOOL: i32 = 1;
    pub const CELL_INT: i32 = 2;
    pub const CELL_DECIMAL: i32 = 3;
    pub const CELL_FLOAT: i32 = 4;
    pub const CELL_TEXT: i32 = 5;
    pub const CELL_DATE: i32 = 6;
    pub const CELL_TIME: i32 = 7;
    pub const CELL_TIMESTAMP: i32 = 8;
    pub const CELL_BYTES: i32 = 9;

    #[repr(C)]
    pub struct DbgwComCell {
        pub kind: i32,
        pub parts: [i32; 7],
        pub i: i64,
        pub f: f64,
        pub text: *mut u16,
        pub text_len: i64,
        pub bytes: *mut u8,
        pub bytes_len: i64,
    }

    #[repr(C)]
    pub struct DbgwComColumn {
        pub name: *mut u16,
        pub name_len: i32,
        pub family: i32,
        pub native_type: i32,
        pub size: u64,
        pub scale: i16,
        pub nullable: i32,
    }

    pub const PARAM_TEXT: i32 = 1;
    pub const PARAM_I16: i32 = 2;
    pub const PARAM_I32: i32 = 3;
    pub const PARAM_REAL: i32 = 4;
    pub const PARAM_DATE: i32 = 5;
    pub const PARAM_BYTES: i32 = 6;

    #[repr(C)]
    pub struct DbgwComParam {
        pub ty: i32,
        pub is_null: i32,
        pub i: i64,
        pub f: f64,
        pub year: i32,
        pub month: i32,
        pub day: i32,
        pub text: *const u16,
        pub text_len: i64,
        pub bytes: *const u8,
        pub bytes_len: i64,
    }

    extern "C" {
        pub fn dbgw_com_check(kind: i32, err: *mut DbgwComError) -> i32;
        pub fn dbgw_com_open(
            kind: i32,
            conn_str: *const u16,
            conn_str_len: i64,
            login_timeout: i32,
            command_timeout: i32,
            err: *mut DbgwComError,
        ) -> *mut c_void;
        pub fn dbgw_com_close(conn: *mut c_void);
        pub fn dbgw_com_info(
            conn: *mut c_void,
            dbms: *mut *mut u16,
            dbms_len: *mut i32,
            provider: *mut *mut u16,
            provider_len: *mut i32,
        );
        pub fn dbgw_com_exec(
            conn: *mut c_void,
            sql: *const u16,
            sql_len: i64,
            params: *const DbgwComParam,
            nparams: i32,
            timeout: i32,
            affected: *mut i64,
            err: *mut DbgwComError,
        ) -> i32;
        pub fn dbgw_com_query(
            conn: *mut c_void,
            sql: *const u16,
            sql_len: i64,
            params: *const DbgwComParam,
            nparams: i32,
            timeout: i32,
            err: *mut DbgwComError,
        ) -> *mut c_void;
        pub fn dbgw_com_columns(cursor: *mut c_void, columns: *mut *const DbgwComColumn) -> i32;
        pub fn dbgw_com_next(cursor: *mut c_void, cells: *mut DbgwComCell, max_cell: i64, err: *mut DbgwComError) -> i32;
        pub fn dbgw_com_free_cells(cells: *mut DbgwComCell, n: i32);
        pub fn dbgw_com_cursor_close(cursor: *mut c_void);
        pub fn dbgw_com_cancel(conn: *mut c_void) -> i32;
        pub fn dbgw_com_can_cancel(conn: *mut c_void) -> i32;
        pub fn dbgw_com_reset(conn: *mut c_void, err: *mut DbgwComError) -> i32;
        pub fn dbgw_com_free_error(err: *mut DbgwComError);
        pub fn dbgw_com_free_string(s: *mut u16);
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Decodes `len` UTF-16 code units; unpaired surrogates are a conversion error.
unsafe fn from_utf16(p: *const u16, len: i64, backend: &str) -> Result<String, WireError> {
    if p.is_null() || len <= 0 {
        return Ok(String::new());
    }
    String::from_utf16(std::slice::from_raw_parts(p, len as usize))
        .map_err(|_| WireError::new(ErrorCode::Conversion, "provider returned invalid UTF-16 text").with_backend(backend))
}

fn take_error(e: &mut ffi::DbgwComError, backend: &str, op: &str) -> WireError {
    let code = ErrorCode::from_i32(e.code).filter(|c| *c != ErrorCode::Ok).unwrap_or(ErrorCode::Internal);
    let message = unsafe { from_utf16(e.message, e.message_len as i64, backend) }
        .unwrap_or_else(|_| "<undecodable provider message>".into());
    let sqlstate = unsafe { from_utf16(e.sqlstate, e.sqlstate_len as i64, backend) }.ok().filter(|s| !s.is_empty());
    let mut w = WireError::new(code, if message.is_empty() { format!("{} failed", op) } else { message })
        .with_backend(backend)
        .with_operation(op);
    w.sqlstate = sqlstate;
    if e.has_native != 0 {
        w.native_code = Some(e.native);
    }
    w.retryable = code == ErrorCode::Timeout;
    unsafe { ffi::dbgw_com_free_error(e) };
    w
}

fn timeout_arg(t: Option<u32>) -> i32 {
    t.map(|v| v.min(i32::MAX as u32) as i32).unwrap_or(-1)
}

pub struct ComBackend {
    kind: i32,
    name: &'static str,
}

impl ComBackend {
    pub fn ado() -> Self {
        ComBackend { kind: ffi::ADO, name: "ado" }
    }

    pub fn oledb() -> Self {
        ComBackend { kind: ffi::OLEDB, name: "oledb" }
    }
}

impl Backend for ComBackend {
    fn name(&self) -> &'static str {
        self.name
    }

    fn check_available(&self) -> Result<String, WireError> {
        let mut e = ffi::DbgwComError::default();
        if unsafe { ffi::dbgw_com_check(self.kind, &mut e) } == 1 {
            Ok(match self.kind {
                ffi::ADO => "ADODB.Connection is registered".into(),
                _ => "OLE DB service components are registered".into(),
            })
        } else {
            Err(take_error(&mut e, self.name, "check"))
        }
    }

    fn connect(&self, spec: &OpenSpec) -> Result<Box<dyn Connection>, WireError> {
        let cs = utf16(&spec.conn_str);
        let mut e = ffi::DbgwComError::default();
        let h = unsafe {
            ffi::dbgw_com_open(
                self.kind,
                cs.as_ptr(),
                cs.len() as i64,
                timeout_arg(spec.login_timeout),
                timeout_arg(spec.command_timeout),
                &mut e,
            )
        };
        if h.is_null() {
            return Err(take_error(&mut e, self.name, "connect"));
        }
        let handle = Arc::new(Handle(h));
        let (mut dbms, mut dbms_len, mut prov, mut prov_len) = (ptr::null_mut(), 0i32, ptr::null_mut(), 0i32);
        unsafe { ffi::dbgw_com_info(h, &mut dbms, &mut dbms_len, &mut prov, &mut prov_len) };
        let take = |p: *mut u16, n: i32| -> Option<String> {
            if p.is_null() {
                return None;
            }
            let s = unsafe { from_utf16(p, n as i64, self.name) }.ok();
            unsafe { ffi::dbgw_com_free_string(p) };
            s.filter(|s| !s.is_empty())
        };
        let dbms = take(dbms, dbms_len);
        let provider = take(prov, prov_len);
        let cancellation = unsafe { ffi::dbgw_com_can_cancel(h) } == 1;
        let caps = Capabilities {
            prepared_parameters: true,
            // Results are read through one forward-only rowset per
            // connection; the session buffers a cursor before another opens.
            multiple_active_cursors: false,
            cancellation,
            transactions: true,
            long_text: true,
            binary_large_objects: true,
            column_metadata: true,
            unicode: true,
            server_side_cursors: true,
            chunked_large_values: false,
        };
        Ok(Box::new(ComConnection { h: handle, name: self.name, caps, dbms, provider }))
    }
}

/// Owns a bridge connection; closed when the last user (connection, cursor
/// or canceller) lets go of it.
struct Handle(*mut c_void);

// The bridge serializes every call on the connection's worker thread, and
// dbgw_com_cancel is documented as callable from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { ffi::dbgw_com_close(self.0) };
    }
}

struct ComCanceller(Arc<Handle>);

impl Canceller for ComCanceller {
    fn cancel(&self) -> bool {
        unsafe { ffi::dbgw_com_cancel(self.0 .0) == 1 }
    }
}

struct ComConnection {
    h: Arc<Handle>,
    name: &'static str,
    caps: Capabilities,
    dbms: Option<String>,
    provider: Option<String>,
}

/// Parameters converted for the bridge, with the buffers they point into.
struct Params {
    texts: Vec<Vec<u16>>,
    raw: Vec<ffi::DbgwComParam>,
}

fn param_error(p: &BoundParam, what: &str, backend: &str) -> WireError {
    WireError::new(ErrorCode::Conversion, format!("parameter %{} ({:?}): {}", p.tag, p.kind, what)).with_backend(backend)
}

fn convert_params(params: &[BoundParam], backend: &str) -> Result<Params, WireError> {
    let mut out = Params { texts: Vec::with_capacity(params.len()), raw: Vec::with_capacity(params.len()) };
    for p in params {
        let mut r = ffi::DbgwComParam {
            ty: 0,
            is_null: 0,
            i: 0,
            f: 0.0,
            year: 0,
            month: 0,
            day: 0,
            text: ptr::null(),
            text_len: 0,
            bytes: ptr::null(),
            bytes_len: 0,
        };
        r.ty = match p.kind {
            ParamKind::String | ParamKind::Text => ffi::PARAM_TEXT,
            ParamKind::Integer => ffi::PARAM_I16,
            ParamKind::Longint => ffi::PARAM_I32,
            ParamKind::Real => ffi::PARAM_REAL,
            ParamKind::Date => ffi::PARAM_DATE,
            ParamKind::Picture | ParamKind::Blob => ffi::PARAM_BYTES,
        };
        match (&p.cell, p.kind) {
            (Cell::Null, _) => r.is_null = 1,
            (Cell::Text(s), ParamKind::String | ParamKind::Text) => {
                // The vector's heap buffer does not move when `texts` grows.
                let t = utf16(s);
                r.text = t.as_ptr();
                r.text_len = t.len() as i64;
                out.texts.push(t);
            }
            (Cell::Int(v), ParamKind::Integer) => {
                r.i = i16::try_from(*v).map_err(|_| param_error(p, "value out of Integer range", backend))? as i64;
            }
            (Cell::Int(v), ParamKind::Longint) => {
                r.i = i32::try_from(*v).map_err(|_| param_error(p, "value out of Longint range", backend))? as i64;
            }
            (Cell::Float(v), ParamKind::Real) => r.f = *v,
            (Cell::Date(d), ParamKind::Date) => {
                r.year = d.0;
                r.month = d.1 as i32;
                r.day = d.2 as i32;
            }
            (Cell::Bytes(b), ParamKind::Blob | ParamKind::Picture) => {
                r.bytes = b.as_ptr();
                r.bytes_len = b.len() as i64;
            }
            _ => {
                return Err(param_error(
                    p,
                    &format!("value of type {:?} is not valid for this parameter kind", p.cell),
                    backend,
                ))
            }
        }
        out.raw.push(r);
    }
    Ok(out)
}

fn family_name(f: i32) -> &'static str {
    match f {
        ffi::CELL_BOOL => "bool",
        ffi::CELL_INT => "int",
        ffi::CELL_DECIMAL => "decimal",
        ffi::CELL_FLOAT => "float",
        ffi::CELL_TEXT => "text",
        ffi::CELL_DATE => "date",
        ffi::CELL_TIME => "time",
        ffi::CELL_TIMESTAMP => "timestamp",
        ffi::CELL_BYTES => "binary",
        _ => "other",
    }
}

impl Connection for ComConnection {
    fn capabilities(&self) -> Capabilities {
        self.caps.clone()
    }

    fn dbms_name(&self) -> Option<String> {
        self.dbms.clone()
    }

    fn driver_name(&self) -> Option<String> {
        self.provider.clone()
    }

    fn query(
        &mut self,
        sql: &str,
        params: &[BoundParam],
        timeout: Option<u32>,
        limits: FetchLimits,
    ) -> Result<Box<dyn Cursor>, WireError> {
        let p = convert_params(params, self.name)?;
        let s = utf16(sql);
        let mut e = ffi::DbgwComError::default();
        let c = unsafe {
            ffi::dbgw_com_query(
                self.h.0,
                s.as_ptr(),
                s.len() as i64,
                p.raw.as_ptr(),
                p.raw.len() as i32,
                timeout_arg(timeout),
                &mut e,
            )
        };
        drop(p);
        if c.is_null() {
            return Err(take_error(&mut e, self.name, "query"));
        }
        // From here on the cursor closes itself on every path.
        let mut cursor = ComCursor { c, _conn: self.h.clone(), name: self.name, columns: Vec::new(), limits, done: false };
        let mut cols: *const ffi::DbgwComColumn = ptr::null();
        let n = unsafe { ffi::dbgw_com_columns(c, &mut cols) };
        for i in 0..n.max(0) as usize {
            let col = unsafe { &*cols.add(i) };
            let name = unsafe { from_utf16(col.name, col.name_len as i64, self.name) }?;
            cursor.columns.push(Column {
                name,
                family: family_name(col.family).to_string(),
                native_type: col.native_type,
                type_name: None,
                size: col.size,
                scale: col.scale,
                nullable: match col.nullable {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                },
            });
        }
        cursor.done = cursor.columns.is_empty();
        Ok(Box::new(cursor))
    }

    fn exec(&mut self, sql: &str, params: &[BoundParam], timeout: Option<u32>) -> Result<Option<i64>, WireError> {
        let p = convert_params(params, self.name)?;
        let s = utf16(sql);
        let mut e = ffi::DbgwComError::default();
        let mut affected: i64 = -1;
        let ok = unsafe {
            ffi::dbgw_com_exec(
                self.h.0,
                s.as_ptr(),
                s.len() as i64,
                p.raw.as_ptr(),
                p.raw.len() as i32,
                timeout_arg(timeout),
                &mut affected,
                &mut e,
            )
        };
        drop(p);
        if ok != 1 {
            return Err(take_error(&mut e, self.name, "exec"));
        }
        Ok(if affected >= 0 { Some(affected) } else { None })
    }

    fn canceller(&self) -> Option<Arc<dyn Canceller>> {
        if self.caps.cancellation {
            Some(Arc::new(ComCanceller(self.h.clone())))
        } else {
            None
        }
    }

    fn reset(&mut self) -> Result<(), WireError> {
        let mut e = ffi::DbgwComError::default();
        if unsafe { ffi::dbgw_com_reset(self.h.0, &mut e) } == 1 {
            Ok(())
        } else {
            Err(take_error(&mut e, self.name, "reset"))
        }
    }
}

struct ComCursor {
    c: *mut c_void,
    // Keeps the connection open until this cursor is closed.
    _conn: Arc<Handle>,
    name: &'static str,
    columns: Vec<Column>,
    limits: FetchLimits,
    done: bool,
}

// See `Handle`: the bridge serializes access on the connection's worker.
unsafe impl Send for ComCursor {}

impl Drop for ComCursor {
    fn drop(&mut self) {
        // Runs before `_conn` is released (fields drop after this).
        unsafe { ffi::dbgw_com_cursor_close(self.c) };
    }
}

fn to_u8(v: i32, what: &str, backend: &str) -> Result<u8, WireError> {
    u8::try_from(v).map_err(|_| WireError::new(ErrorCode::Conversion, format!("invalid {} {}", what, v)).with_backend(backend))
}

fn convert_cell(c: &ffi::DbgwComCell, backend: &str) -> Result<Cell, WireError> {
    let p = &c.parts;
    Ok(match c.kind {
        ffi::CELL_NULL => Cell::Null,
        ffi::CELL_BOOL => Cell::Bool(c.i != 0),
        ffi::CELL_INT => Cell::Int(c.i),
        ffi::CELL_FLOAT => Cell::Float(c.f),
        ffi::CELL_DECIMAL => Cell::Decimal(unsafe { from_utf16(c.text, c.text_len, backend) }?),
        ffi::CELL_TEXT => Cell::Text(unsafe { from_utf16(c.text, c.text_len, backend) }?),
        ffi::CELL_DATE => Cell::Date(Date(p[0], to_u8(p[1], "month", backend)?, to_u8(p[2], "day", backend)?)),
        ffi::CELL_TIME => Cell::Time(Time(
            to_u8(p[3], "hour", backend)?,
            to_u8(p[4], "minute", backend)?,
            to_u8(p[5], "second", backend)?,
            p[6].max(0) as u32,
        )),
        ffi::CELL_TIMESTAMP => Cell::Timestamp(Timestamp(
            p[0],
            to_u8(p[1], "month", backend)?,
            to_u8(p[2], "day", backend)?,
            to_u8(p[3], "hour", backend)?,
            to_u8(p[4], "minute", backend)?,
            to_u8(p[5], "second", backend)?,
            p[6].max(0) as u32,
        )),
        ffi::CELL_BYTES => Cell::Bytes(if c.bytes.is_null() || c.bytes_len <= 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(c.bytes, c.bytes_len as usize) }.to_vec()
        }),
        k => return Err(WireError::new(ErrorCode::Internal, format!("unknown cell kind {}", k)).with_backend(backend)),
    })
}

impl Cursor for ComCursor {
    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn next_row(&mut self) -> Result<Option<Vec<Cell>>, WireError> {
        if self.done {
            return Ok(None);
        }
        let n = self.columns.len();
        let mut cells: Vec<ffi::DbgwComCell> = (0..n)
            .map(|_| ffi::DbgwComCell {
                kind: 0,
                parts: [0; 7],
                i: 0,
                f: 0.0,
                text: ptr::null_mut(),
                text_len: 0,
                bytes: ptr::null_mut(),
                bytes_len: 0,
            })
            .collect();
        let mut e = ffi::DbgwComError::default();
        let max_cell = self.limits.max_cell_bytes.min(i64::MAX as usize) as i64;
        let r = unsafe { ffi::dbgw_com_next(self.c, cells.as_mut_ptr(), max_cell, &mut e) };
        match r {
            1 => {
                let row: Result<Vec<Cell>, WireError> = cells.iter().map(|c| convert_cell(c, self.name)).collect();
                unsafe { ffi::dbgw_com_free_cells(cells.as_mut_ptr(), n as i32) };
                row.map(Some)
            }
            0 => {
                self.done = true;
                Ok(None)
            }
            _ => {
                self.done = true;
                Err(take_error(&mut e, self.name, "fetch"))
            }
        }
    }
}
