//! 单次请求由 Hyper 驱动；连接和响应同属调用 future，取消时一起释放。
mod limits;
mod live;
pub use live::{Event, HttpReply, LiveLimits, serve_live};
mod pool;
pub use pool::{HttpClient, PoolLimits, StreamResponse, client};
#[cfg(test)]
#[path = "../../../../test/rust/runtime/net/http_live.rs"]
mod live_tests;
#[cfg(test)]
#[path = "../../../../test/rust/runtime/net/http_pool.rs"]
mod pool_tests;
mod server;
mod service;
#[cfg(test)]
#[path = "../../../../test/rust/runtime/net/http_stream.rs"]
mod stream_tests;
#[cfg(test)]
#[path = "../../../../test/rust/runtime/net/http_websocket.rs"]
mod websocket_tests;
pub use server::serve;
#[cfg(feature = "upload")]
pub(crate) use server::serve_upload;
#[cfg(feature = "api")]
pub(crate) use server::serve_with_peer;
#[cfg(all(test, feature = "auth"))]
#[path = "../../../../test/rust/runtime/auth/request.rs"]
mod auth_tests;
#[cfg(feature = "upload")]
mod raw;
#[cfg(test)]
#[path = "../../../../test/rust/runtime/net/http_server.rs"]
mod server_tests;
#[cfg(test)]
#[path = "../../../../test/rust/runtime/net/http.rs"]
mod tests;
pub mod websocket;
mod wire;
use bytes::Bytes;
#[cfg(feature = "auth")]
use hyper::http::uri::Authority;
use hyper::{HeaderMap, Method, http::uri::PathAndQuery};
use hyper_util::rt::{TokioExecutor, TokioIo};
pub use limits::{Http2Limits, Limits};
#[cfg(feature = "upload")]
pub use raw::Body;
use std::{
    io,
    net::{IpAddr, SocketAddr},
};
#[cfg(feature = "auth")]
pub(crate) use wire::{Origin, port};

#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub name: String,
    pub value: Bytes,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: Vec<Header>,
    pub body: Bytes,
}

/// 传输边界已验证的 Host、目标及原生头部，供路由与认证直接读取。
pub(crate) struct RequestHead {
    pub(crate) method: Method,
    pub(crate) target: PathAndQuery,
    pub(crate) headers: HeaderMap,
    #[cfg(feature = "auth")]
    pub(crate) authority: Authority,
}

pub struct IncomingRequest {
    pub(crate) head: RequestHead,
    pub body: Bytes,
}

impl IncomingRequest {
    pub fn method(&self) -> &str {
        self.head.method.as_str()
    }

    pub fn path(&self) -> &str {
        self.head.target.path()
    }

    fn into_value(self) -> Request {
        Request {
            method: self.head.method.as_str().into(),
            target: self.head.target.as_str().into(),
            headers: wire::received(&self.head.headers),
            body: self.body,
        }
    }
}
#[derive(Clone, Debug)]
pub struct StreamRequest<T> {
    pub method: String,
    pub target: String,
    pub headers: Vec<Header>,
    pub body: crate::stream::AsyncStream<T>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: i64,
    pub headers: Vec<Header>,
    pub body: Bytes,
}

pub async fn send(
    address: &str,
    port: i64,
    request: Request,
    limits: &Limits,
) -> io::Result<Response> {
    let checked = limits.check()?;
    let address = address.parse::<IpAddr>().map_err(invalid)?;
    let port = u16::try_from(port).map_err(invalid)?;
    let request = wire::request(request, &checked, None)?;
    tokio::time::timeout(checked.timeout, async {
        let stream = tokio::net::TcpStream::connect(SocketAddr::new(address, port)).await?;
        stream.set_nodelay(true)?;
        let stream = TokioIo::new(stream);
        if let Some(h2) = &checked.http2 {
            let (mut sender, connection) =
                hyper::client::conn::http2::Builder::new(TokioExecutor::new())
                    .initial_stream_window_size(h2.stream_window_bytes as u32)
                    .initial_connection_window_size(h2.connection_window_bytes as u32)
                    .adaptive_window(false)
                    .max_frame_size(16384)
                    .max_send_buf_size(16384)
                    .max_concurrent_streams(h2.streams as u32)
                    .max_header_list_size(checked.headers as u32)
                    .handshake(stream)
                    .await
                    .map_err(io::Error::other)?;
            let response = async {
                let response = sender
                    .send_request(request)
                    .await
                    .map_err(io::Error::other)?;
                receive(response, &checked).await
            };
            return drive(connection, response).await;
        }
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_buf_size(checked.headers)
            .handshake(stream)
            .await
            .map_err(io::Error::other)?;
        let response = async {
            let response = sender
                .send_request(request)
                .await
                .map_err(io::Error::other)?;
            receive(response, &checked).await
        };
        drive(connection, response).await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "HTTP request timed out"))?
}

async fn drive(
    connection: impl Future<Output = Result<(), hyper::Error>>,
    response: impl Future<Output = io::Result<Response>>,
) -> io::Result<Response> {
    tokio::pin!(connection, response);
    tokio::select! {
        biased;
        result = &mut response => result,
        // 连接正常结束可能刚好交付最后一帧；先领取已完成的响应。
        result = &mut connection => {
            let response = response.await;
            match (response, result) {
                (Ok(value), _) => Ok(value),
                (Err(_), Err(error)) => Err(io::Error::other(error)),
                (Err(error), Ok(())) => Err(error),
            }
        }
    }
}

async fn receive(
    response: hyper::Response<hyper::body::Incoming>,
    limits: &limits::Checked,
) -> io::Result<Response> {
    let (parts, body) = response.into_parts();
    wire::response_head(&parts, limits)?;
    let body = wire::body(body, limits).await?;
    let status = parts.status.as_u16();
    if matches!(status, 204 | 205 | 304) && !body.is_empty() {
        return Err(invalid("invalid HTTP response status or body"));
    }
    let headers = wire::received(&parts.headers);
    Ok(Response {
        status: i64::from(status),
        headers,
        body,
    })
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, error)
}
