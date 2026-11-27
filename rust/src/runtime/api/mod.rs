//! 自动 API 只承担入口协议；连接、任务、JSON 和认证使用已有运行库。
pub mod catalog;
pub mod config;
mod cookie;
mod input;
mod request;
mod session;
pub mod web;
#[cfg(feature = "upload")]
pub use crate::http::Body;
pub use crate::http::IncomingRequest;
use crate::{
    Bytes,
    http::{Header, Response},
};
pub use config::{Config, Settings};
pub use cookie::{CookieOptions, SameSite};
pub use input::{json, query};
pub use request::{RequestContext, RequestError};
pub use session::Session;
use std::{future::Future, io, time::Duration};

pub struct Error {
    pub status: u16,
    pub reason: String,
}
impl Error {
    pub fn new(status: u16, reason: impl Into<String>) -> Self {
        Self {
            status,
            reason: reason.into(),
        }
    }
    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::new(400, reason)
    }
}
impl From<String> for Error {
    fn from(reason: String) -> Self {
        Self::new(500, reason)
    }
}
impl From<crate::auth::Error> for Error {
    fn from(error: crate::auth::Error) -> Self {
        Self::new(error.status(), error.to_string())
    }
}
impl From<crate::database::Error> for Error {
    fn from(error: crate::database::Error) -> Self {
        Self::new(500, error.to_string())
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.reason.fmt(f)
    }
}

pub fn response(result: Result<Vec<u8>, Error>) -> Response {
    let (status, body) = match result {
        Ok(body) => (200, body),
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::json!({"event":"api_error","status":error.status,"reason":error.reason})
            );
            let message = match error.status {
                400 => "invalid request",
                401 => "unauthorized",
                403 => "forbidden",
                404 => "not found",
                405 => "method not allowed",
                409 => "conflict",
                429 => "too many requests",
                _ => "internal error",
            };
            (
                error.status,
                serde_json::json!({"code":error.status,"message":message,"data":null})
                    .to_string()
                    .into_bytes(),
            )
        }
    };
    Response {
        status: i64::from(status),
        headers: vec![Header {
            name: "content-type".into(),
            value: Bytes::from_static(b"application/json; charset=utf-8"),
        }],
        body: body.into(),
    }
}

pub fn method_not_allowed(allow: &'static str) -> Response {
    let mut response = response(Err(Error::new(405, "method not allowed")));
    response.headers.push(Header {
        name: "allow".into(),
        value: Bytes::from_static(allow.as_bytes()),
    });
    response
}

/// 路由与响应 Future 在入口装箱：hyper、h2、tokio 的服务栈只在运行库里按这两个具体类型编译一次，
/// 不再随每个应用的路由类型重新实例化；每请求一次装箱的成本用自动 API 对照测量。
type Work = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Response, String>> + Send>>;
type Route = Box<
    dyn Fn(IncomingRequest, std::sync::Arc<crate::task::Scope>, std::net::SocketAddr) -> Work
        + Send
        + Sync,
>;
type Served<'a> = std::pin::Pin<Box<dyn Future<Output = io::Result<Drain>> + 'a>>;

pub enum Drain {
    Completed,
    Expired,
}
impl Drain {
    pub fn result(self) -> io::Result<()> {
        match self {
            Self::Completed => Ok(()),
            Self::Expired => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "HTTP shutdown deadline expired",
            )),
        }
    }
}

pub async fn serve<const SCHEDULED: bool, Handler, Reply>(
    scope: &crate::task::Scope,
    listener: &crate::net::Listener,
    limits: &crate::http::Limits,
    tls: Option<&crate::tls::ServerTls>,
    shutdown: Duration,
    route: Handler,
) -> io::Result<Drain>
where
    Handler: Fn(IncomingRequest, std::sync::Arc<crate::task::Scope>, std::net::SocketAddr) -> Reply
        + Send
        + Sync
        + 'static,
    Reply: std::future::Future<Output = Result<Response, String>> + Send + 'static,
{
    let route: Route = Box::new(move |request, scope, peer| Box::pin(route(request, scope, peer)));
    serve_boxed(SCHEDULED, scope, listener, limits, tls, shutdown, route).await
}

fn serve_boxed<'a>(
    scheduled: bool,
    scope: &'a crate::task::Scope,
    listener: &'a crate::net::Listener,
    limits: &'a crate::http::Limits,
    tls: Option<&'a crate::tls::ServerTls>,
    shutdown: Duration,
    route: Route,
) -> Served<'a> {
    if scheduled {
        Box::pin(run::<true>(scope, listener, limits, tls, shutdown, route))
    } else {
        Box::pin(run::<false>(scope, listener, limits, tls, shutdown, route))
    }
}

async fn run<const SCHEDULED: bool>(
    scope: &crate::task::Scope,
    listener: &crate::net::Listener,
    limits: &crate::http::Limits,
    tls: Option<&crate::tls::ServerTls>,
    shutdown: Duration,
    route: Route,
) -> io::Result<Drain> {
    drain(
        listener,
        shutdown,
        crate::http::serve_with_peer::<SCHEDULED, _, _>(scope, route, listener, limits, tls),
    )
    .await
}

async fn drain(
    listener: &crate::net::Listener,
    shutdown: Duration,
    server: impl Future<Output = io::Result<()>>,
) -> io::Result<Drain> {
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => result?,
        result = crate::task::shutdown() => {
            result?;
            listener.close()?;
            match tokio::time::timeout(shutdown, server).await {
                Ok(result) => result?,
                Err(_) => return Ok(Drain::Expired),
            }
        }
    }
    Ok(Drain::Completed)
}

/// HTTP 到期会取消连接；队列仍按自己的期限排空。
#[cfg(feature = "job")]
pub async fn with_workers(
    server: impl Future<Output = io::Result<Drain>>,
    workers: Vec<crate::job::Workers>,
    shutdown_ms: i64,
) -> io::Result<Drain> {
    let (http, ()) = futures_util::future::try_join(server, async {
        crate::job::serve(workers, shutdown_ms)
            .await
            .map_err(io::Error::other)
    })
    .await?;
    Ok(http)
}

#[cfg(feature = "upload")]
type UploadRoute = Box<
    dyn Fn(IncomingRequest, Body, std::sync::Arc<crate::task::Scope>, std::net::SocketAddr) -> Work
        + Send
        + Sync,
>;

#[cfg(feature = "upload")]
pub async fn serve_upload<Handler, Reply>(
    scope: &crate::task::Scope,
    listener: &crate::net::Listener,
    limits: &crate::http::Limits,
    tls: Option<&crate::tls::ServerTls>,
    shutdown: Duration,
    route: Handler,
) -> io::Result<Drain>
where
    Handler: Fn(IncomingRequest, Body, std::sync::Arc<crate::task::Scope>, std::net::SocketAddr) -> Reply
        + Send
        + Sync
        + 'static,
    Reply: std::future::Future<Output = Result<Response, String>> + Send + 'static,
{
    let route: UploadRoute =
        Box::new(move |request, body, scope, peer| Box::pin(route(request, body, scope, peer)));
    serve_upload_boxed(scope, listener, limits, tls, shutdown, route).await
}

#[cfg(feature = "upload")]
fn serve_upload_boxed<'a>(
    scope: &'a crate::task::Scope,
    listener: &'a crate::net::Listener,
    limits: &'a crate::http::Limits,
    tls: Option<&'a crate::tls::ServerTls>,
    shutdown: Duration,
    route: UploadRoute,
) -> Served<'a> {
    Box::pin(drain(
        listener,
        shutdown,
        crate::http::serve_upload(scope, route, listener, limits, tls),
    ))
}
/// 非 multipart 路由继续使用原有 JSON 正文限额，不把上传限额套到所有 API。
#[cfg(feature = "upload")]
pub async fn collect_body(body: Body) -> Result<Bytes, Error> {
    body.collect().await.map_err(|e| {
        let status = if e
            .get_ref()
            .is_some_and(|cause| cause.is::<http_body_util::LengthLimitError>())
        {
            413
        } else {
            400
        };
        Error::new(status, e.to_string())
    })
}
