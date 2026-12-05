//! DBGateway protocol, version 1.
//!
//! See `protocol/specification.md` at the repository root for the normative
//! description. This crate is shared by the gateway and the plugin client so
//! that both sides use one implementation of framing and message types.

pub mod connstr;
pub mod errors;
pub mod frame;
pub mod messages;
pub mod sqltags;
pub mod value;

pub use errors::{ErrorCode, WireError};
pub use frame::{FrameLimits, Message};
pub use messages::*;
pub use value::{Date, Time, Timestamp, Value};

/// Protocol major version carried in every frame header.
pub const PROTOCOL_MAJOR: u8 = 1;
/// Protocol minor version negotiated in `hello`.
pub const PROTOCOL_MINOR: u16 = 0;
/// Default TCP port of the gateway.
pub const DEFAULT_PORT: u16 = 19790;
