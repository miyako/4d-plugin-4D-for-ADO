//! Minimal ODBC 3.x declarations, loaded dynamically from the platform's
//! driver manager. Only the Unicode (`...W`) entry points are used for text.
//!
//! Loading at run time (instead of linking) lets one universal macOS binary
//! work with whichever driver manager is installed, and lets the gateway
//! report a clear diagnostic when none is installed.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use libloading::Library;
use std::ffi::c_void;

pub type SQLHANDLE = *mut c_void;
pub type SQLHENV = SQLHANDLE;
pub type SQLHDBC = SQLHANDLE;
pub type SQLHSTMT = SQLHANDLE;
pub type SQLHWND = *mut c_void;
pub type SQLPOINTER = *mut c_void;
pub type SQLSMALLINT = i16;
pub type SQLUSMALLINT = u16;
pub type SQLINTEGER = i32;
pub type SQLUINTEGER = u32;
pub type SQLLEN = isize;
pub type SQLULEN = usize;
pub type SQLRETURN = i16;
/// Wide character pointer. The element width (2 or 4 bytes) is decided at run
/// time from the driver manager (`WideWidth`).
pub type SQLWCHARPTR = *mut c_void;

pub const SQL_HANDLE_ENV: SQLSMALLINT = 1;
pub const SQL_HANDLE_DBC: SQLSMALLINT = 2;
pub const SQL_HANDLE_STMT: SQLSMALLINT = 3;

pub const SQL_SUCCESS: SQLRETURN = 0;
pub const SQL_SUCCESS_WITH_INFO: SQLRETURN = 1;
pub const SQL_STILL_EXECUTING: SQLRETURN = 2;
pub const SQL_NEED_DATA: SQLRETURN = 99;
pub const SQL_NO_DATA: SQLRETURN = 100;
pub const SQL_ERROR: SQLRETURN = -1;
pub const SQL_INVALID_HANDLE: SQLRETURN = -2;

pub const SQL_ATTR_ODBC_VERSION: SQLINTEGER = 200;
pub const SQL_OV_ODBC3: usize = 3;
pub const SQL_ATTR_LOGIN_TIMEOUT: SQLINTEGER = 103;
pub const SQL_ATTR_AUTOCOMMIT: SQLINTEGER = 102;
pub const SQL_AUTOCOMMIT_ON: usize = 1;
pub const SQL_ATTR_QUERY_TIMEOUT: SQLINTEGER = 0;
pub const SQL_IS_UINTEGER: SQLINTEGER = -5;
pub const SQL_IS_INTEGER: SQLINTEGER = -6;

pub const SQL_DRIVER_NOPROMPT: SQLUSMALLINT = 0;
pub const SQL_NTS: SQLINTEGER = -3;
pub const SQL_NULL_DATA: SQLLEN = -1;
pub const SQL_NO_TOTAL: SQLLEN = -4;

pub const SQL_CLOSE: SQLUSMALLINT = 0;
pub const SQL_UNBIND: SQLUSMALLINT = 2;
pub const SQL_RESET_PARAMS: SQLUSMALLINT = 3;

pub const SQL_COMMIT: SQLSMALLINT = 0;
pub const SQL_ROLLBACK: SQLSMALLINT = 1;

pub const SQL_PARAM_INPUT: SQLSMALLINT = 1;

pub const SQL_FETCH_NEXT: SQLUSMALLINT = 1;
pub const SQL_FETCH_FIRST: SQLUSMALLINT = 2;

// C data types
pub const SQL_C_CHAR: SQLSMALLINT = 1;
pub const SQL_C_WCHAR: SQLSMALLINT = -8;
pub const SQL_C_SSHORT: SQLSMALLINT = -15;
pub const SQL_C_SLONG: SQLSMALLINT = -16;
pub const SQL_C_SBIGINT: SQLSMALLINT = -25;
pub const SQL_C_DOUBLE: SQLSMALLINT = 8;
pub const SQL_C_BIT: SQLSMALLINT = -7;
pub const SQL_C_BINARY: SQLSMALLINT = -2;
pub const SQL_C_TYPE_DATE: SQLSMALLINT = 91;
pub const SQL_C_TYPE_TIME: SQLSMALLINT = 92;
pub const SQL_C_TYPE_TIMESTAMP: SQLSMALLINT = 93;

// SQL data types
pub const SQL_UNKNOWN_TYPE: SQLSMALLINT = 0;
pub const SQL_CHAR: SQLSMALLINT = 1;
pub const SQL_NUMERIC: SQLSMALLINT = 2;
pub const SQL_DECIMAL: SQLSMALLINT = 3;
pub const SQL_INTEGER: SQLSMALLINT = 4;
pub const SQL_SMALLINT: SQLSMALLINT = 5;
pub const SQL_FLOAT: SQLSMALLINT = 6;
pub const SQL_REAL: SQLSMALLINT = 7;
pub const SQL_DOUBLE: SQLSMALLINT = 8;
pub const SQL_DATETIME: SQLSMALLINT = 9; // also ODBC 2 SQL_DATE
pub const SQL_TIME_V2: SQLSMALLINT = 10;
pub const SQL_TIMESTAMP_V2: SQLSMALLINT = 11;
pub const SQL_VARCHAR: SQLSMALLINT = 12;
pub const SQL_TYPE_DATE: SQLSMALLINT = 91;
pub const SQL_TYPE_TIME: SQLSMALLINT = 92;
pub const SQL_TYPE_TIMESTAMP: SQLSMALLINT = 93;
pub const SQL_LONGVARCHAR: SQLSMALLINT = -1;
pub const SQL_BINARY: SQLSMALLINT = -2;
pub const SQL_VARBINARY: SQLSMALLINT = -3;
pub const SQL_LONGVARBINARY: SQLSMALLINT = -4;
pub const SQL_BIGINT: SQLSMALLINT = -5;
pub const SQL_TINYINT: SQLSMALLINT = -6;
pub const SQL_BIT: SQLSMALLINT = -7;
pub const SQL_WCHAR: SQLSMALLINT = -8;
pub const SQL_WVARCHAR: SQLSMALLINT = -9;
pub const SQL_WLONGVARCHAR: SQLSMALLINT = -10;
pub const SQL_GUID: SQLSMALLINT = -11;

// SQLGetInfo
pub const SQL_MAX_CONCURRENT_ACTIVITIES: SQLUSMALLINT = 1;
pub const SQL_DRIVER_NAME: SQLUSMALLINT = 6;
pub const SQL_DBMS_NAME: SQLUSMALLINT = 17;
pub const SQL_TXN_CAPABLE: SQLUSMALLINT = 46;
pub const SQL_GETDATA_EXTENSIONS: SQLUSMALLINT = 81;

// SQLColAttribute
pub const SQL_DESC_UNSIGNED: SQLUSMALLINT = 8;
pub const SQL_DESC_TYPE_NAME: SQLUSMALLINT = 14;

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct SQL_DATE_STRUCT {
    pub year: SQLSMALLINT,
    pub month: SQLUSMALLINT,
    pub day: SQLUSMALLINT,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct SQL_TIME_STRUCT {
    pub hour: SQLUSMALLINT,
    pub minute: SQLUSMALLINT,
    pub second: SQLUSMALLINT,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct SQL_TIMESTAMP_STRUCT {
    pub year: SQLSMALLINT,
    pub month: SQLUSMALLINT,
    pub day: SQLUSMALLINT,
    pub hour: SQLUSMALLINT,
    pub minute: SQLUSMALLINT,
    pub second: SQLUSMALLINT,
    pub fraction: SQLUINTEGER,
}

macro_rules! odbc_api {
    ($( $name:ident : fn( $($arg:ty),* ) -> $ret:ty ; )*) => {
        pub struct Api {
            $( pub $name: unsafe extern "system" fn($($arg),*) -> $ret, )*
            _lib: Library,
        }

        impl Api {
            /// # Safety
            /// `lib` must be an ODBC driver manager exporting these symbols
            /// with the standard ODBC prototypes.
            pub unsafe fn load(lib: Library) -> Result<Api, String> {
                $(
                    let $name = *lib
                        .get::<unsafe extern "system" fn($($arg),*) -> $ret>(concat!(stringify!($name), "\0").as_bytes())
                        .map_err(|e| format!("symbol {} not found: {}", stringify!($name), e))?;
                )*
                Ok(Api { $($name,)* _lib: lib })
            }
        }
    };
}

odbc_api! {
    SQLAllocHandle: fn(SQLSMALLINT, SQLHANDLE, *mut SQLHANDLE) -> SQLRETURN;
    SQLFreeHandle: fn(SQLSMALLINT, SQLHANDLE) -> SQLRETURN;
    SQLSetEnvAttr: fn(SQLHENV, SQLINTEGER, SQLPOINTER, SQLINTEGER) -> SQLRETURN;
    SQLSetConnectAttrW: fn(SQLHDBC, SQLINTEGER, SQLPOINTER, SQLINTEGER) -> SQLRETURN;
    SQLDriverConnectW: fn(SQLHDBC, SQLHWND, SQLWCHARPTR, SQLSMALLINT, SQLWCHARPTR, SQLSMALLINT, *mut SQLSMALLINT, SQLUSMALLINT) -> SQLRETURN;
    SQLDisconnect: fn(SQLHDBC) -> SQLRETURN;
    SQLGetInfoW: fn(SQLHDBC, SQLUSMALLINT, SQLPOINTER, SQLSMALLINT, *mut SQLSMALLINT) -> SQLRETURN;
    SQLExecDirectW: fn(SQLHSTMT, SQLWCHARPTR, SQLINTEGER) -> SQLRETURN;
    SQLPrepareW: fn(SQLHSTMT, SQLWCHARPTR, SQLINTEGER) -> SQLRETURN;
    SQLExecute: fn(SQLHSTMT) -> SQLRETURN;
    SQLBindParameter: fn(SQLHSTMT, SQLUSMALLINT, SQLSMALLINT, SQLSMALLINT, SQLSMALLINT, SQLULEN, SQLSMALLINT, SQLPOINTER, SQLLEN, *mut SQLLEN) -> SQLRETURN;
    SQLNumResultCols: fn(SQLHSTMT, *mut SQLSMALLINT) -> SQLRETURN;
    SQLDescribeColW: fn(SQLHSTMT, SQLUSMALLINT, SQLWCHARPTR, SQLSMALLINT, *mut SQLSMALLINT, *mut SQLSMALLINT, *mut SQLULEN, *mut SQLSMALLINT, *mut SQLSMALLINT) -> SQLRETURN;
    SQLColAttributeW: fn(SQLHSTMT, SQLUSMALLINT, SQLUSMALLINT, SQLPOINTER, SQLSMALLINT, *mut SQLSMALLINT, *mut SQLLEN) -> SQLRETURN;
    SQLFetch: fn(SQLHSTMT) -> SQLRETURN;
    SQLGetData: fn(SQLHSTMT, SQLUSMALLINT, SQLSMALLINT, SQLPOINTER, SQLLEN, *mut SQLLEN) -> SQLRETURN;
    SQLRowCount: fn(SQLHSTMT, *mut SQLLEN) -> SQLRETURN;
    SQLMoreResults: fn(SQLHSTMT) -> SQLRETURN;
    SQLFreeStmt: fn(SQLHSTMT, SQLUSMALLINT) -> SQLRETURN;
    SQLGetDiagRecW: fn(SQLSMALLINT, SQLHANDLE, SQLSMALLINT, SQLWCHARPTR, *mut SQLINTEGER, SQLWCHARPTR, SQLSMALLINT, *mut SQLSMALLINT) -> SQLRETURN;
    SQLCancel: fn(SQLHSTMT) -> SQLRETURN;
    SQLSetStmtAttrW: fn(SQLHSTMT, SQLINTEGER, SQLPOINTER, SQLINTEGER) -> SQLRETURN;
    SQLEndTran: fn(SQLSMALLINT, SQLHANDLE, SQLSMALLINT) -> SQLRETURN;
    SQLDriversW: fn(SQLHENV, SQLUSMALLINT, SQLWCHARPTR, SQLSMALLINT, *mut SQLSMALLINT, SQLWCHARPTR, SQLSMALLINT, *mut SQLSMALLINT) -> SQLRETURN;
    SQLDataSourcesW: fn(SQLHENV, SQLUSMALLINT, SQLWCHARPTR, SQLSMALLINT, *mut SQLSMALLINT, SQLWCHARPTR, SQLSMALLINT, *mut SQLSMALLINT) -> SQLRETURN;
}

pub fn succeeded(r: SQLRETURN) -> bool {
    r == SQL_SUCCESS || r == SQL_SUCCESS_WITH_INFO
}

/// Width in bytes of `SQLWCHAR` for the loaded driver manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WideWidth {
    /// UTF-16: Windows and unixODBC.
    Two,
    /// UTF-32 (`wchar_t`): iODBC on macOS/Unix.
    Four,
}

impl WideWidth {
    pub fn bytes(self) -> usize {
        match self {
            WideWidth::Two => 2,
            WideWidth::Four => 4,
        }
    }

    /// Encode with a terminating NUL. Returns the buffer and the length in
    /// characters (without the terminator).
    pub fn encode(self, s: &str) -> (Vec<u8>, usize) {
        let mut out = Vec::with_capacity((s.len() + 1) * self.bytes());
        let mut n = 0;
        match self {
            WideWidth::Two => {
                for u in s.encode_utf16() {
                    out.extend_from_slice(&u.to_ne_bytes());
                    n += 1;
                }
                out.extend_from_slice(&0u16.to_ne_bytes());
            }
            WideWidth::Four => {
                for c in s.chars() {
                    out.extend_from_slice(&(c as u32).to_ne_bytes());
                    n += 1;
                }
                out.extend_from_slice(&0u32.to_ne_bytes());
            }
        }
        (out, n)
    }

    /// Decode exactly `bytes` (no terminator). Invalid sequences are an error;
    /// they are never replaced with substitution characters.
    pub fn decode(self, bytes: &[u8]) -> Result<String, String> {
        match self {
            WideWidth::Two => {
                let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
                String::from_utf16(&units).map_err(|_| "driver returned invalid UTF-16 text".to_string())
            }
            WideWidth::Four => {
                let mut s = String::with_capacity(bytes.len() / 4);
                for c in bytes.chunks_exact(4) {
                    let v = u32::from_ne_bytes([c[0], c[1], c[2], c[3]]);
                    s.push(char::from_u32(v).ok_or_else(|| "driver returned invalid UTF-32 text".to_string())?);
                }
                Ok(s)
            }
        }
    }
}

/// Candidate driver-manager libraries, in preference order.
pub fn default_library_candidates() -> Vec<String> {
    if cfg!(windows) {
        vec!["odbc32.dll".into()]
    } else if cfg!(target_os = "macos") {
        vec![
            "libodbc.2.dylib".into(),
            "/opt/homebrew/lib/libodbc.2.dylib".into(),
            "/usr/local/lib/libodbc.2.dylib".into(),
            "libiodbc.2.dylib".into(),
            "/usr/local/iODBC/lib/libiodbc.2.dylib".into(),
            "/Library/Frameworks/iODBC.framework/iODBC".into(),
        ]
    } else {
        vec!["libodbc.so.2".into(), "libodbc.so".into(), "libiodbc.so.2".into()]
    }
}

pub fn width_for_library(path: &str) -> WideWidth {
    if cfg!(windows) {
        WideWidth::Two
    } else if path.to_ascii_lowercase().contains("iodbc") {
        WideWidth::Four
    } else {
        WideWidth::Two
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_round_trip() {
        for w in [WideWidth::Two, WideWidth::Four] {
            let s = "abc 日本語 😀 é\u{301}";
            let (buf, n) = w.encode(s);
            assert_eq!(buf.len(), (n + 1) * w.bytes());
            let back = w.decode(&buf[..n * w.bytes()]).unwrap();
            assert_eq!(back, s);
        }
    }

    #[test]
    fn invalid_utf16_rejected() {
        let lone = 0xD800u16.to_ne_bytes();
        assert!(WideWidth::Two.decode(&lone).is_err());
        assert!(WideWidth::Four.decode(&0x110000u32.to_ne_bytes()).is_err());
    }
}
