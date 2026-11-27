//! 协议资源限额只在发送入口验证，内部使用转换后的值。
use super::invalid;
use std::{io, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Http2Limits {
    pub streams: i64,
    pub stream_window_bytes: i64,
    pub connection_window_bytes: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub header_bytes: i64,
    pub body_bytes: i64,
    pub timeout_ms: i64,
    pub connections: i64,
    pub http2: Option<Http2Limits>,
}
#[derive(Clone)]
pub(super) struct Checked {
    pub headers: usize,
    pub body: usize,
    pub timeout: Duration,
    pub connections: usize,
    pub http2: Option<Http2Limits>,
}
impl Limits {
    pub(super) fn check(&self) -> io::Result<Checked> {
        let headers = usize::try_from(self.header_bytes).map_err(invalid)?;
        let body = usize::try_from(self.body_bytes).map_err(invalid)?;
        if headers < 8192 || !(1..=65536).contains(&self.connections) || self.timeout_ms <= 0 {
            return Err(invalid("invalid HTTP limits"));
        }
        let timeout = Duration::from_millis(self.timeout_ms as u64);
        tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| invalid("invalid HTTP deadline"))?;
        if let Some(h2) = &self.http2
            && (!(1..=65536 / self.connections).contains(&h2.streams)
                || !(1..=2147483647).contains(&h2.stream_window_bytes)
                || !(65535..=2147483647).contains(&h2.connection_window_bytes)
                || headers > u32::MAX as usize)
        {
            return Err(invalid("invalid HTTP/2 limits"));
        }
        Ok(Checked {
            connections: self.connections as usize,
            headers,
            body,
            timeout,
            http2: self.http2,
        })
    }
}
