//! Request and response bodies (the JSON payload of a message).

use crate::errors::{ErrorCode, WireError};
use crate::value::Value;
use serde::{Deserialize, Serialize};

/// Parameter kinds, one per legacy `DBGateway_Add*Parameter` command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamKind {
    String,
    Text,
    Integer,
    Longint,
    Real,
    Date,
    Picture,
    Blob,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Param {
    /// Tag number: `%1` is tag 1.
    pub tag: u32,
    pub kind: ParamKind,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "snake_case")]
pub enum Request {
    /// Must be the first request on a connection.
    Hello(Hello),
    Auth { method: String, token: String },
    Open(Open),
    Close { conn: u32 },
    Query { conn: u32, sql: String, #[serde(default)] params: Vec<Param> },
    Exec { conn: u32, sql: String, #[serde(default)] params: Vec<Param> },
    Fetch { cursor: u32, max_rows: u32 },
    /// Retrieve a deferred value of the last row returned by `fetch`.
    GetValue { cursor: u32, column: u32 },
    CloseCursor { cursor: u32 },
    Ping,
    /// Sent on a separate connection, right after `hello`, to cancel the
    /// request currently executing in another session.
    Cancel { session: String, key: String },
    Info,
    Bye,
}

impl Request {
    pub fn op_name(&self) -> &'static str {
        match self {
            Request::Hello(_) => "hello",
            Request::Auth { .. } => "auth",
            Request::Open(_) => "open",
            Request::Close { .. } => "close",
            Request::Query { .. } => "query",
            Request::Exec { .. } => "exec",
            Request::Fetch { .. } => "fetch",
            Request::GetValue { .. } => "get_value",
            Request::CloseCursor { .. } => "close_cursor",
            Request::Ping => "ping",
            Request::Cancel { .. } => "cancel",
            Request::Info => "info",
            Request::Bye => "bye",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub client: String,
    pub major: u8,
    pub minor: u16,
    /// Binary/text cells larger than this are returned as `deferred`.
    #[serde(default)]
    pub inline_max: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloResult {
    pub server: String,
    pub major: u8,
    pub minor: u16,
    pub session: String,
    /// Secret used to cancel requests of this session from another connection.
    pub cancel_key: String,
    pub auth_required: bool,
    pub auth_methods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// Native connection string with all `DBGW_*` attributes removed.
    pub conn_str: String,
    /// `odbc`, `oledb`, `ado` or `auto`.
    pub backend: String,
    #[serde(default)]
    pub login_timeout: Option<u32>,
    #[serde(default)]
    pub command_timeout: Option<u32>,
    #[serde(default)]
    pub app_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Capabilities {
    pub prepared_parameters: bool,
    pub multiple_active_cursors: bool,
    pub cancellation: bool,
    pub transactions: bool,
    pub long_text: bool,
    pub binary_large_objects: bool,
    pub column_metadata: bool,
    pub unicode: bool,
    pub server_side_cursors: bool,
    pub chunked_large_values: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenResult {
    pub conn: u32,
    pub backend: String,
    pub capabilities: Capabilities,
    #[serde(default)]
    pub dbms_name: Option<String>,
    #[serde(default)]
    pub driver_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    /// Canonical type family: text, int, decimal, float, bool, date, time,
    /// timestamp, binary, other.
    pub family: String,
    /// Backend-native type code (ODBC SQL type, OLE DB DBTYPE, ADO DataTypeEnum).
    pub native_type: i32,
    #[serde(default)]
    pub type_name: Option<String>,
    pub size: u64,
    pub scale: i16,
    #[serde(default)]
    pub nullable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryResult {
    pub cursor: u32,
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecResult {
    /// `None` when the backend cannot report it.
    pub rows_affected: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FetchResult {
    pub rows: Vec<Vec<Value>>,
    /// True once the cursor is exhausted; no further rows will be returned.
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValueResult {
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InfoResult {
    pub server: String,
    pub version: String,
    pub backends: Vec<BackendInfo>,
    pub limits: serde_json::Value,
    pub sessions: u32,
    #[serde(default)]
    pub pool: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackendInfo {
    pub name: String,
    pub available: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Empty {}

/// Response envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<WireError>,
}

impl Response {
    pub fn ok<T: Serialize>(v: &T) -> Response {
        match serde_json::to_value(v) {
            Ok(j) => Response { ok: true, result: Some(j), error: None },
            Err(e) => Response::err(WireError::new(ErrorCode::Internal, format!("serialize: {}", e))),
        }
    }

    pub fn err(e: WireError) -> Response {
        Response { ok: false, result: None, error: Some(e) }
    }

    pub fn into_result<T: serde::de::DeserializeOwned>(self) -> Result<T, WireError> {
        if self.ok {
            let v = self.result.unwrap_or(serde_json::Value::Object(Default::default()));
            serde_json::from_value(v)
                .map_err(|e| WireError::new(ErrorCode::Protocol, format!("bad response body: {}", e)))
        } else {
            Err(self
                .error
                .unwrap_or_else(|| WireError::new(ErrorCode::Protocol, "error response without error body")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_encoding() {
        let r = Request::Ping;
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"op":"ping"}"#);
        let r = Request::Query {
            conn: 1,
            sql: "select %1".into(),
            params: vec![Param { tag: 1, kind: ParamKind::Text, value: Value::Text("x".into()) }],
        };
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(
            s,
            r#"{"op":"query","args":{"conn":1,"sql":"select %1","params":[{"tag":1,"kind":"text","value":{"text":"x"}}]}}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&s).unwrap(), r);
    }

    #[test]
    fn unknown_op_is_rejected() {
        assert!(serde_json::from_str::<Request>(r#"{"op":"drop_everything"}"#).is_err());
    }

    #[test]
    fn response_round_trip() {
        let r = Response::ok(&ExecResult { rows_affected: Some(3) });
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(s, r#"{"ok":true,"result":{"rows_affected":3}}"#);
        let back: Response = serde_json::from_str(&s).unwrap();
        assert_eq!(back.into_result::<ExecResult>().unwrap().rows_affected, Some(3));
        let e = Response::err(WireError::new(ErrorCode::Backend, "x"));
        let back: Response = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(back.into_result::<ExecResult>().unwrap_err().code, 1019);
    }
}
