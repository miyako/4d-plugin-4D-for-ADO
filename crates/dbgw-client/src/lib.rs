//! Client library behind the 4D plugin.
//!
//! * [`api`] implements the 27 legacy commands in Rust (handles, error state,
//!   parameters, row buffering, conversions). It is what the integration
//!   tests exercise.
//! * [`ffi`] exposes [`api`] through a small C ABI with UTF-16 strings, so
//!   the C++ plugin layer only marshals 4D values.

pub mod api;
pub mod convert;
pub mod ffi;
pub mod net;
