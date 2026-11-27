//! 回复句柄管理一次响应；协议、连接与请求验证复用普通 HTTP 服务。
mod body;
mod reply;
mod server;
mod sse;
use super::{Header, Request, Response, invalid, limits::Checked, service, wire};
use bytes::Bytes;
pub use reply::HttpReply;
pub use server::serve_live;
pub use sse::Event;
use std::{io, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LiveLimits {
    pub chunk_bytes: i64,
    pub idle_ms: i64,
    pub heartbeat_ms: i64,
}
#[derive(Clone, Copy)]
struct Live {
    chunk: usize,
    idle: Duration,
    heartbeat: Duration,
}
impl LiveLimits {
    fn check(self) -> io::Result<Live> {
        if self.idle_ms <= 0 || self.heartbeat_ms <= 0 || self.heartbeat_ms >= self.idle_ms {
            return Err(invalid(
                "HTTP heartbeat must be positive and shorter than idle timeout",
            ));
        }
        Ok(Live {
            chunk: crate::io::read_limit(self.chunk_bytes)?,
            idle: Duration::from_millis(self.idle_ms as u64),
            heartbeat: Duration::from_millis(self.heartbeat_ms as u64),
        })
    }
}
