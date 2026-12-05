//! Stable error codes shared by gateway, client library and 4D plugin.
//!
//! These numbers are what `DBGateway_ErrorCode` returns. They are part of the
//! public contract: never renumber an existing code.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ErrorCode {
    Ok = 0,
    InvalidConnection = 1001,
    InvalidSelection = 1002,
    GatewayUnreachable = 1003,
    ConnectionLost = 1004,
    Protocol = 1005,
    Timeout = 1006,
    Tls = 1007,
    AuthFailed = 1008,
    InvalidArgument = 1009,
    NoCurrentRow = 1010,
    FieldIndex = 1011,
    Conversion = 1012,
    Overflow = 1013,
    NullValue = 1014,
    MissingParameter = 1015,
    TagSyntax = 1016,
    LimitExceeded = 1017,
    Unsupported = 1018,
    Backend = 1019,
    BackendConnect = 1020,
    Cancelled = 1021,
    Internal = 1022,
    VersionMismatch = 1023,
    Config = 1024,
    BackendUnavailable = 1025,
    Busy = 1026,
}

impl ErrorCode {
    pub const ALL: &'static [ErrorCode] = &[
        ErrorCode::Ok,
        ErrorCode::InvalidConnection,
        ErrorCode::InvalidSelection,
        ErrorCode::GatewayUnreachable,
        ErrorCode::ConnectionLost,
        ErrorCode::Protocol,
        ErrorCode::Timeout,
        ErrorCode::Tls,
        ErrorCode::AuthFailed,
        ErrorCode::InvalidArgument,
        ErrorCode::NoCurrentRow,
        ErrorCode::FieldIndex,
        ErrorCode::Conversion,
        ErrorCode::Overflow,
        ErrorCode::NullValue,
        ErrorCode::MissingParameter,
        ErrorCode::TagSyntax,
        ErrorCode::LimitExceeded,
        ErrorCode::Unsupported,
        ErrorCode::Backend,
        ErrorCode::BackendConnect,
        ErrorCode::Cancelled,
        ErrorCode::Internal,
        ErrorCode::VersionMismatch,
        ErrorCode::Config,
        ErrorCode::BackendUnavailable,
        ErrorCode::Busy,
    ];

    pub fn as_i32(self) -> i32 {
        self as i32
    }

    pub fn from_i32(v: i32) -> Option<ErrorCode> {
        Self::ALL.iter().copied().find(|c| c.as_i32() == v)
    }

    /// Stable category name used in the wire error envelope and in logs.
    pub fn category(self) -> &'static str {
        match self {
            ErrorCode::Ok => "ok",
            ErrorCode::InvalidConnection => "invalid_connection",
            ErrorCode::InvalidSelection => "invalid_selection",
            ErrorCode::GatewayUnreachable => "gateway_unreachable",
            ErrorCode::ConnectionLost => "connection_lost",
            ErrorCode::Protocol => "protocol",
            ErrorCode::Timeout => "timeout",
            ErrorCode::Tls => "tls",
            ErrorCode::AuthFailed => "auth_failed",
            ErrorCode::InvalidArgument => "invalid_argument",
            ErrorCode::NoCurrentRow => "no_current_row",
            ErrorCode::FieldIndex => "field_index",
            ErrorCode::Conversion => "conversion",
            ErrorCode::Overflow => "overflow",
            ErrorCode::NullValue => "null_value",
            ErrorCode::MissingParameter => "missing_parameter",
            ErrorCode::TagSyntax => "tag_syntax",
            ErrorCode::LimitExceeded => "limit_exceeded",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::Backend => "backend",
            ErrorCode::BackendConnect => "backend_connect",
            ErrorCode::Cancelled => "cancelled",
            ErrorCode::Internal => "internal",
            ErrorCode::VersionMismatch => "version_mismatch",
            ErrorCode::Config => "config",
            ErrorCode::BackendUnavailable => "backend_unavailable",
            ErrorCode::Busy => "busy",
        }
    }

    pub fn from_category(s: &str) -> Option<ErrorCode> {
        Self::ALL.iter().copied().find(|c| c.category() == s)
    }
}

/// Structured error carried in a failed response and stored as the
/// per-connection "last error" by the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireError {
    pub code: i32,
    pub category: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// SQLSTATE (ODBC), hex HRESULT (OLE DB / ADO) or other native class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sqlstate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_code: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(default)]
    pub retryable: bool,
}

impl WireError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        WireError {
            code: code.as_i32(),
            category: code.category().to_string(),
            message: message.into(),
            backend: None,
            sqlstate: None,
            native_code: None,
            operation: None,
            retryable: false,
        }
    }

    pub fn with_operation(mut self, op: &str) -> Self {
        if self.operation.is_none() {
            self.operation = Some(op.to_string());
        }
        self
    }

    pub fn with_backend(mut self, backend: &str) -> Self {
        self.backend = Some(backend.to_string());
        self
    }

    pub fn retryable(mut self, r: bool) -> Self {
        self.retryable = r;
        self
    }

    pub fn error_code(&self) -> ErrorCode {
        ErrorCode::from_i32(self.code).unwrap_or(ErrorCode::Internal)
    }

    /// Text returned by `DBGateway_ErrorString`.
    pub fn display_string(&self) -> String {
        let mut s = String::new();
        if let Some(b) = &self.backend {
            s.push('[');
            s.push_str(b);
            s.push_str("] ");
        }
        if let Some(st) = &self.sqlstate {
            s.push('[');
            s.push_str(st);
            s.push_str("] ");
        }
        if let Some(n) = self.native_code {
            s.push_str(&format!("[native {}] ", n));
        }
        s.push_str(&self.message);
        s
    }
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {}", self.code, self.category, self.display_string())
    }
}

impl std::error::Error for WireError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in ErrorCode::ALL {
            assert!(seen.insert(c.as_i32()), "duplicate code {:?}", c);
            assert_eq!(ErrorCode::from_i32(c.as_i32()), Some(*c));
            assert_eq!(ErrorCode::from_category(c.category()), Some(*c));
        }
    }

    #[test]
    fn display_string_includes_native_details() {
        let mut e = WireError::new(ErrorCode::Backend, "no such table: t");
        e.backend = Some("odbc".into());
        e.sqlstate = Some("HY000".into());
        e.native_code = Some(1);
        assert_eq!(e.display_string(), "[odbc] [HY000] [native 1] no such table: t");
    }
}
