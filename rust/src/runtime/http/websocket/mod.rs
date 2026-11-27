//! 握手、消息帧、自动 Pong 和关闭握手由 tungstenite 实现。
mod client;
mod session;
mod upgrade;
use super::invalid;
use bytes::Bytes;
pub use client::{connect, open};
pub use session::WebSocket;
use std::{io, time::Duration};
use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::WebSocketConfig};
use tokio_util::either::Either;
pub(crate) use upgrade::Upgrade;
pub use upgrade::accept;

// 静态分派三种实际传输；只有较大的 TLS 状态装箱。
type Transport = Either<
    Either<tokio::net::TcpStream, Box<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>>,
    hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>,
>;
type Wire = WebSocketStream<Transport>;

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Text(String),
    Binary(Bytes),
    Ping(Bytes),
    Pong(Bytes),
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub message_bytes: i64,
    pub idle_ms: i64,
    pub write_ms: i64,
}
#[derive(Clone, Copy)]
struct Checked {
    message: usize,
    idle: Duration,
    write: Duration,
    config: WebSocketConfig,
}
impl Limits {
    fn check(&self) -> io::Result<Checked> {
        let message = crate::io::read_limit(self.message_bytes)?;
        if self.idle_ms <= 0 || self.write_ms <= 0 {
            return Err(invalid("WebSocket deadlines must be positive"));
        }
        let config = WebSocketConfig::default()
            .read_buffer_size(4096)
            .write_buffer_size(0)
            .max_write_buffer_size(
                message
                    .max(125)
                    .checked_add(4096)
                    .ok_or_else(|| invalid("WebSocket buffer limit overflow"))?,
            )
            .max_message_size(Some(message))
            .max_frame_size(Some(message.max(125)));
        Ok(Checked {
            message,
            idle: Duration::from_millis(self.idle_ms as u64),
            write: Duration::from_millis(self.write_ms as u64),
            config,
        })
    }
}
