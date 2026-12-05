//! Backend adapter interface. Every backend (ODBC, OLE DB, ADO) implements
//! these traits; nothing backend-specific crosses this boundary.

#[cfg(windows)]
pub mod com;
pub mod odbc;

use dbgw_protocol::messages::{Capabilities, Column, ParamKind};
use dbgw_protocol::value::{Date, Time, Timestamp};
use dbgw_protocol::WireError;
use std::sync::Arc;

/// Owned cell value produced by a backend. Mirrors `dbgw_protocol::Value`
/// but carries binary data inline.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Decimal(String),
    Float(f64),
    Text(String),
    Date(Date),
    Time(Time),
    Timestamp(Timestamp),
    Bytes(Vec<u8>),
}

impl Cell {
    /// Approximate in-memory size, used for buffering limits.
    pub fn approx_size(&self) -> usize {
        match self {
            Cell::Text(s) | Cell::Decimal(s) => s.len() + 16,
            Cell::Bytes(b) => b.len() + 16,
            _ => 16,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoundParam {
    pub tag: u32,
    pub kind: ParamKind,
    pub cell: Cell,
}

#[derive(Debug, Clone)]
pub struct OpenSpec {
    pub conn_str: String,
    pub login_timeout: Option<u32>,
    pub command_timeout: Option<u32>,
    pub app_name: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct FetchLimits {
    pub max_cell_bytes: usize,
}

/// Cancels the statement currently executing on a connection. Must be safe
/// to call from another thread at any time, including when nothing runs.
pub trait Canceller: Send + Sync {
    fn cancel(&self) -> bool;
}

pub trait Backend: Send + Sync {
    fn name(&self) -> &'static str;
    /// Ok when the backend can be used on this host (driver manager present,
    /// COM available...). The error explains what is missing.
    fn check_available(&self) -> Result<String, WireError>;
    fn connect(&self, spec: &OpenSpec) -> Result<Box<dyn Connection>, WireError>;
}

pub trait Connection: Send {
    fn capabilities(&self) -> Capabilities;
    fn dbms_name(&self) -> Option<String> {
        None
    }
    fn driver_name(&self) -> Option<String> {
        None
    }
    /// Execute SQL (already translated to native `?` markers) and open a cursor.
    /// `params` are in marker order.
    fn query(&mut self, sql: &str, params: &[BoundParam], timeout: Option<u32>, limits: FetchLimits)
        -> Result<Box<dyn Cursor>, WireError>;
    /// Execute SQL that does not return rows.
    fn exec(&mut self, sql: &str, params: &[BoundParam], timeout: Option<u32>) -> Result<Option<i64>, WireError>;
    fn canceller(&self) -> Option<Arc<dyn Canceller>>;
    /// Restore a clean session state before the connection is pooled:
    /// roll back any open transaction and re-enable autocommit.
    fn reset(&mut self) -> Result<(), WireError>;
}

pub trait Cursor: Send {
    fn columns(&self) -> &[Column];
    /// Next row, or `None` at end of results.
    fn next_row(&mut self) -> Result<Option<Vec<Cell>>, WireError>;
}

/// The set of backends compiled into this gateway. `odbc` is `None` when the
/// ODBC backend is disabled in the configuration; otherwise it holds the
/// configured driver manager (or `None` inside for the default).
pub fn registry(odbc: Option<Option<String>>) -> Vec<Arc<dyn Backend>> {
    let mut v: Vec<Arc<dyn Backend>> = Vec::new();
    if let Some(library) = odbc {
        v.push(Arc::new(odbc::OdbcBackend::new(library)));
    }
    #[cfg(windows)]
    {
        v.push(Arc::new(com::ComBackend::oledb()));
        v.push(Arc::new(com::ComBackend::ado()));
    }
    v
}
