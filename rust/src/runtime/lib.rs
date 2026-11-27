//! Dever 的必要值语义适配；容器、Decimal 和故障隔离使用成熟库与 Rust 标准库。

#[cfg(feature = "api")]
pub mod api;
#[cfg(feature = "auth")]
pub mod auth;
pub mod channel;
pub mod collection;
pub mod crypto;
#[cfg(feature = "database")]
pub mod database;
#[cfg(feature = "http")]
pub mod http;
pub mod io;
#[cfg(feature = "job")]
pub mod job;
#[cfg(feature = "net")]
pub mod net;
#[cfg(feature = "process")]
pub mod process;
pub mod stream;
pub mod task;
#[cfg(feature = "tls")]
pub mod tls;
pub use bytes::Bytes;
#[cfg(feature = "upload")]
pub mod upload;
pub mod value;
#[cfg(feature = "wire")]
pub mod wire;

#[cfg(feature = "worker")]
pub mod worker;
