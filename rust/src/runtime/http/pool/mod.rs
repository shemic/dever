//! 固定 origin；Hyper 管连接复用，许可限定真实连接和在途请求，Scope 管退出。
mod connector;
mod download;
mod upload;
use super::wire::Origin;
use super::{Limits, Request, Response, invalid, limits::Checked, receive, wire};
use crate::{
    task::{Protocol, Scope},
    tls::ClientTls,
};
use bytes::Bytes;
use connector::Connector;
pub use download::StreamResponse;
use http_body_util::Either;
use hyper_util::{client::legacy::Client, rt::TokioTimer};
use std::{fmt, io, net::ToSocketAddrs, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Clone, Copy, Debug)]
pub struct PoolLimits {
    pub idle_ms: i64,
    pub chunk_bytes: i64,
    pub read_ms: i64,
}

struct State {
    client: Client<Connector, upload::Body>,
    origin: Origin,
    limits: Checked,
    requests: Arc<Semaphore>,
    chunk: usize,
    read: Duration,
    protocol: Protocol,
}

#[derive(Clone)]
pub struct HttpClient(Arc<State>);
impl fmt::Debug for HttpClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("HttpClient")
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.protocol.cancel.cancel();
    }
}

pub async fn client(
    origin: &str,
    tls: &ClientTls,
    limits: &Limits,
    pool: &PoolLimits,
    scope: &Scope,
) -> io::Result<HttpClient> {
    let origin = Origin::parse(origin)?;
    let limits = limits.check()?;
    let idle = u64::try_from(pool.idle_ms)
        .map(Duration::from_millis)
        .map_err(invalid)?;
    if idle.is_zero() || tokio::time::Instant::now().checked_add(idle).is_none() {
        return Err(invalid("invalid HTTP pool idle timeout"));
    }
    let chunk = crate::io::read_limit(pool.chunk_bytes)?;
    let read = u64::try_from(pool.read_ms)
        .map(Duration::from_millis)
        .map_err(invalid)?;
    if read.is_zero() || tokio::time::Instant::now().checked_add(read).is_none() {
        return Err(invalid("invalid HTTP response read timeout"));
    }
    // 固定 origin 的地址在创建时解析一次；DNS 使用已有有界 worker 并等待真实收尾。
    let host = origin.host.clone();
    let port = origin.port;
    let addresses = scope
        .within(async |scope| {
            tokio::time::timeout(
                limits.timeout,
                scope.parallel(move || {
                    (host.as_str(), port)
                        .to_socket_addrs()
                        .map(Iterator::collect::<Vec<_>>)
                }),
            )
            .await
            .map_err(|_| timed_out())?
            .map_err(|error| io::Error::other(format!("HTTP DNS worker: {error:?}")))?
        })
        .await?;
    let protocol = scope.protocol();
    let mut builder = Client::builder(protocol.clone());
    builder
        .pool_timer(TokioTimer::new())
        .timer(TokioTimer::new())
        .pool_idle_timeout(idle)
        .pool_max_idle_per_host(limits.connections)
        .http1_max_buf_size(limits.headers)
        .retry_canceled_requests(false);
    if let Some(h2) = &limits.http2 {
        builder
            .http2_only(true)
            .http2_initial_stream_window_size(h2.stream_window_bytes as u32)
            .http2_initial_connection_window_size(h2.connection_window_bytes as u32)
            .http2_adaptive_window(false)
            .http2_max_frame_size(16384)
            .http2_max_send_buf_size(16384)
            .http2_max_header_list_size(limits.headers as u32);
    }
    // Hyper 对一个 origin 共享一条 H2 连接；应用流限额不能被对端 SETTINGS 放大。
    let requests = limits
        .http2
        .as_ref()
        .map_or(limits.connections, |h2| h2.streams as usize);
    let client = builder.build(Connector::new(&origin, addresses, tls, &limits));
    Ok(HttpClient(Arc::new(State {
        client,
        origin,
        limits,
        requests: Arc::new(Semaphore::new(requests)),
        chunk,
        read,
        protocol,
    })))
}

impl HttpClient {
    pub async fn request(&self, request: Request) -> io::Result<Response> {
        let state = &self.0;
        let request = wire::request(request, &state.limits, Some(&state.origin))?.map(Either::Left);
        tokio::select! {
            biased;
            () = state.protocol.cancel.cancelled() => Err(closed()),
            result = tokio::time::timeout(state.limits.timeout, async {
                let _permit = state.requests.acquire().await.map_err(|_| closed())?;
                let response = state.client.request(request).await.map_err(protocol_error)?;
                receive(response, &state.limits).await
            }) => result.map_err(|_| timed_out())?,
        }
    }

    pub async fn close(&self) -> io::Result<()> {
        if self.0.protocol.cancel.is_cancelled() {
            return Err(closed());
        }
        self.0.requests.close();
        self.0.protocol.close().await;
        Ok(())
    }
}
fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "HTTP client is closed")
}
fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "HTTP client operation timed out")
}

fn protocol_error(error: hyper_util::client::legacy::Error) -> io::Error {
    use std::fmt::Write;
    // Hyper 的顶层 Display 只给出 Connect/Send；在语言错误边界保留 TLS/系统原因。
    let mut message = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        write!(message, ": {error}").unwrap();
        cause = error.source();
    }
    io::Error::other(message)
}
