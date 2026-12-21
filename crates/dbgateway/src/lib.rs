//! DBGateway library: used by the `dbgateway` executable and by integration tests.

pub mod auth;
pub mod backend;
pub mod config;
pub mod log;
pub mod pool;
pub mod server;
pub mod service;
pub mod session;
pub mod tls;

pub use config::Config;
pub use server::{start, ServerHandle};
