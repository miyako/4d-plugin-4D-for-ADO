//! C ABI used by the 4D plugin (`plugin/src/dbgw_client.h`).
//!
//! * Strings cross the boundary as UTF-16 (`PA_Unichar`), pointer + length,
//!   without terminator. Invalid UTF-16 is rejected, never replaced.
//! * Returned buffers are owned by Rust and must be released with
//!   `dbgw_free_u16` / `dbgw_free_bytes`.
//! * No function unwinds into C: panics become `internal` errors.

use crate::api::{self, ParamValue};
use dbgw_protocol::messages::ParamKind;
use dbgw_protocol::value::Date;
use dbgw_protocol::{ErrorCode, WireError};
use std::panic::{catch_unwind, AssertUnwindSafe};

#[repr(C)]
pub struct DbgwU16 {
    pub ptr: *mut u16,
    pub len: usize,
}

#[repr(C)]
pub struct DbgwBytes {
    pub ptr: *mut u8,
    pub len: usize,
}

fn u16_out(s: &str) -> DbgwU16 {
    let v: Vec<u16> = s.encode_utf16().collect();
    let b = v.into_boxed_slice();
    let len = b.len();
    DbgwU16 { ptr: Box::into_raw(b) as *mut u16, len }
}

fn bytes_out(v: Vec<u8>) -> DbgwBytes {
    let b = v.into_boxed_slice();
    let len = b.len();
    DbgwBytes { ptr: Box::into_raw(b) as *mut u8, len }
}

fn empty_u16() -> DbgwU16 {
    u16_out("")
}

/// # Safety
/// `ptr` must point to `len` readable `u16` values (or be null with len 0).
unsafe fn u16_in(ptr: *const u16, len: usize) -> Result<String, WireError> {
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() {
        return Err(WireError::new(ErrorCode::InvalidArgument, "null text pointer"));
    }
    let s = std::slice::from_raw_parts(ptr, len);
    String::from_utf16(s).map_err(|_| WireError::new(ErrorCode::InvalidArgument, "text contains invalid UTF-16"))
}

/// Run `f`, converting a panic into an `internal` error on the handle
/// (`sel` = selection handle, 0 = process-level).
fn guard<T>(proc: i32, sel: i32, default: T, f: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => {
            let e = WireError::new(ErrorCode::Internal, "internal error in the plugin client library");
            let _ = catch_unwind(AssertUnwindSafe(|| api::record_error(proc, sel, sel != 0, e)));
            default
        }
    }
}

macro_rules! text_arg {
    ($proc:expr, $conn:expr, $ptr:expr, $len:expr, $default:expr, $sel:expr) => {
        match unsafe { u16_in($ptr, $len) } {
            Ok(s) => s,
            Err(e) => {
                api::record_error($proc, $conn, $sel, e);
                return $default;
            }
        }
    };
}

#[no_mangle]
pub extern "C" fn dbgw_free_u16(b: DbgwU16) {
    if !b.ptr.is_null() {
        unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(b.ptr, b.len))) };
    }
}

#[no_mangle]
pub extern "C" fn dbgw_free_bytes(b: DbgwBytes) {
    if !b.ptr.is_null() {
        unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(b.ptr, b.len))) };
    }
}

/// # Safety
/// Pointers must reference `*_len` UTF-16 code units.
#[no_mangle]
pub unsafe extern "C" fn dbgw_connect(proc: i32, host: *const u16, host_len: usize, cs: *const u16, cs_len: usize) -> i32 {
    guard(proc, 0, 0, || {
        let h = text_arg!(proc, 0, host, host_len, 0, false);
        let c = text_arg!(proc, 0, cs, cs_len, 0, false);
        api::connect(proc, &h, &c)
    })
}

#[no_mangle]
pub extern "C" fn dbgw_close(proc: i32, conn: i32) {
    guard(proc, 0, (), || api::close(proc, conn))
}

#[no_mangle]
pub extern "C" fn dbgw_error_code(proc: i32, conn: i32) -> i32 {
    guard(proc, 0, 1022, || api::error_code(proc, conn))
}

#[no_mangle]
pub extern "C" fn dbgw_error_string(proc: i32, conn: i32) -> DbgwU16 {
    guard(proc, 0, empty_u16(), || u16_out(&api::error_string(proc, conn)))
}

/// # Safety
/// `sql` must reference `len` UTF-16 code units.
#[no_mangle]
pub unsafe extern "C" fn dbgw_select(proc: i32, conn: i32, sql: *const u16, len: usize) -> i32 {
    guard(proc, 0, 0, || {
        let s = text_arg!(proc, conn, sql, len, 0, false);
        api::select(proc, conn, &s)
    })
}

/// # Safety
/// `sql` must reference `len` UTF-16 code units.
#[no_mangle]
pub unsafe extern "C" fn dbgw_execute(proc: i32, conn: i32, sql: *const u16, len: usize) {
    guard(proc, 0, (), || {
        let s = text_arg!(proc, conn, sql, len, (), false);
        api::execute(proc, conn, &s)
    })
}

#[no_mangle]
pub extern "C" fn dbgw_field_count(proc: i32, sel: i32) -> i32 {
    guard(proc, sel, 0, || api::field_count(proc, sel))
}

/// Returns 1 and sets `*out` on success, 0 on error (nothing allocated).
///
/// # Safety
/// `out` must be valid.
#[no_mangle]
pub unsafe extern "C" fn dbgw_field_name(proc: i32, sel: i32, idx: i32, out: *mut DbgwU16) -> i32 {
    match guard(proc, sel, None, || api::try_field_name(proc, sel, idx)) {
        Some(s) if !out.is_null() => {
            *out = u16_out(&s);
            1
        }
        _ => 0,
    }
}

#[no_mangle]
pub extern "C" fn dbgw_next_row(proc: i32, sel: i32) -> i32 {
    guard(proc, sel, 0, || api::next_row(proc, sel))
}

#[no_mangle]
pub extern "C" fn dbgw_close_select(proc: i32, sel: i32) {
    guard(proc, sel, (), || api::close_select(proc, sel))
}

// Getters: return 1 and write `*out` on success; return 0 on error, in
// which case `*out` is untouched and the error is recorded.

macro_rules! getter {
    ($name:ident, $f:path, $t:ty, $map:expr) => {
        /// # Safety
        /// `out` must be valid.
        #[no_mangle]
        pub unsafe extern "C" fn $name(proc: i32, sel: i32, idx: i32, out: *mut $t) -> i32 {
            match guard(proc, sel, None, || $f(proc, sel, idx)) {
                Some(v) if !out.is_null() => {
                    *out = $map(v);
                    1
                }
                _ => 0,
            }
        }
    };
}

getter!(dbgw_get_text, api::try_get_text, DbgwU16, |s: String| u16_out(&s));
getter!(dbgw_get_integer, api::try_get_integer, i16, |v| v);
getter!(dbgw_get_longint, api::try_get_longint, i32, |v| v);
getter!(dbgw_get_real, api::try_get_real, f64, |v| v);
getter!(dbgw_get_time, api::try_get_time, i32, |v| v);
getter!(dbgw_get_blob, api::try_get_blob, DbgwBytes, bytes_out);
getter!(dbgw_get_picture, api::try_get_picture, DbgwBytes, bytes_out);

/// Date as day/month/year; 0/0/0 is the empty 4D date.
#[repr(C)]
pub struct DbgwDate {
    pub day: i16,
    pub month: i16,
    pub year: i16,
}

getter!(dbgw_get_date, api::try_get_date, DbgwDate, |v: Option<Date>| match v {
    Some(Date(y, m, d)) => DbgwDate { day: d as i16, month: m as i16, year: y as i16 },
    None => DbgwDate { day: 0, month: 0, year: 0 },
});

/// Record an error found by the plugin layer on a selection's connection.
///
/// # Safety
/// `msg` must reference `len` UTF-16 code units.
#[no_mangle]
pub unsafe extern "C" fn dbgw_set_selection_error(proc: i32, sel: i32, code: i32, msg: *const u16, len: usize) {
    guard(proc, sel, (), || {
        let m = u16_in(msg, len).unwrap_or_else(|_| "plugin error".into());
        let code = ErrorCode::from_i32(code).unwrap_or(ErrorCode::Internal);
        api::set_selection_error(proc, sel, code, &m);
    })
}

/// `is_string` selects String (1) or Text (0) parameter kind.
///
/// # Safety
/// `v` must reference `len` UTF-16 code units.
#[no_mangle]
pub unsafe extern "C" fn dbgw_add_text(proc: i32, conn: i32, tag: i32, v: *const u16, len: usize, is_string: i32) {
    guard(proc, 0, (), || {
        let s = text_arg!(proc, conn, v, len, (), false);
        let kind = if is_string != 0 { ParamKind::String } else { ParamKind::Text };
        api::add_param(proc, conn, tag, kind, ParamValue::Text(s))
    })
}

#[no_mangle]
pub extern "C" fn dbgw_add_integer(proc: i32, conn: i32, tag: i32, v: i32) {
    guard(proc, 0, (), || api::add_param(proc, conn, tag, ParamKind::Integer, ParamValue::Int(v as i64)))
}

#[no_mangle]
pub extern "C" fn dbgw_add_longint(proc: i32, conn: i32, tag: i32, v: i32) {
    guard(proc, 0, (), || api::add_param(proc, conn, tag, ParamKind::Longint, ParamValue::Int(v as i64)))
}

#[no_mangle]
pub extern "C" fn dbgw_add_real(proc: i32, conn: i32, tag: i32, v: f64) {
    guard(proc, 0, (), || api::add_param(proc, conn, tag, ParamKind::Real, ParamValue::Real(v)))
}

/// 0/0/0 is the empty 4D date and is bound as SQL NULL.
#[no_mangle]
pub extern "C" fn dbgw_add_date(proc: i32, conn: i32, tag: i32, day: i16, month: i16, year: i16) {
    guard(proc, 0, (), || {
        let v = if day == 0 && month == 0 && year == 0 {
            None
        } else {
            let d = Date(year as i32, month.clamp(0, 255) as u8, day.clamp(0, 255) as u8);
            if !dbgw_protocol::value::is_valid_date(&d) || year < 1 || month > 12 || day > 31 {
                api::record_error(
                    proc,
                    conn,
                    false,
                    WireError::new(ErrorCode::Conversion, format!("invalid date {:04}-{:02}-{:02}", year, month, day)),
                );
                return;
            }
            Some(d)
        };
        api::add_param(proc, conn, tag, ParamKind::Date, ParamValue::Date(v))
    })
}

/// `is_picture` selects Picture (1) or Blob (0) parameter kind.
///
/// # Safety
/// `data` must reference `len` readable bytes (or be null with len 0).
#[no_mangle]
pub unsafe extern "C" fn dbgw_add_bytes(proc: i32, conn: i32, tag: i32, data: *const u8, len: usize, is_picture: i32) {
    guard(proc, 0, (), || {
        let v = if len == 0 || data.is_null() { Vec::new() } else { std::slice::from_raw_parts(data, len).to_vec() };
        let kind = if is_picture != 0 { ParamKind::Picture } else { ParamKind::Blob };
        api::add_param(proc, conn, tag, kind, ParamValue::Bytes(v))
    })
}

#[no_mangle]
pub extern "C" fn dbgw_process_ended(proc: i32) {
    guard(proc, 0, (), || api::process_ended(proc))
}

#[no_mangle]
pub extern "C" fn dbgw_shutdown() {
    guard(0, 0, (), api::shutdown)
}
