//! Hyper 驱动协议；连接属于 serve 的 Scope，关闭监听器只停止接入并排空在途请求。
use super::{IncomingRequest, Limits, Request, Response, invalid, limits::Checked};
use crate::{net::Listener, task::Scope, tls::ServerTls};
use futures_util::{TryStreamExt, stream};
use hyper::body::{Body, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::{future::Future, io, sync::Arc};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;

pub async fn serve<const SCHEDULED: bool, Route, Work>(
    scope: &Scope,
    route: Route,
    listener: &Listener,
    limits: &Limits,
    tls: Option<&ServerTls>,
) -> io::Result<()>
where
    Route: Fn(Request, Arc<Scope>) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Response, String>> + Send + 'static,
{
    serve_with_peer::<SCHEDULED, _, _>(
        scope,
        move |request, scope, _peer| route(request.into_value(), scope),
        listener,
        limits,
        tls,
    )
    .await
}

pub(crate) async fn serve_with_peer<const SCHEDULED: bool, Route, Work>(
    scope: &Scope,
    route: Route,
    listener: &Listener,
    limits: &Limits,
    tls: Option<&ServerTls>,
) -> io::Result<()>
where
    Route: Fn(IncomingRequest, Arc<Scope>, std::net::SocketAddr) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Response, String>> + Send + 'static,
{
    serve_dispatch(
        scope,
        route,
        listener,
        limits,
        tls,
        super::service::respond::<SCHEDULED, _, _>,
    )
    .await
}

pub(super) async fn serve_dispatch<Route, Dispatch, Work, B>(
    scope: &Scope,
    route: Route,
    listener: &Listener,
    limits: &Limits,
    tls: Option<&ServerTls>,
    dispatch: Dispatch,
) -> io::Result<()>
where
    Route: Send + Sync + 'static,
    Dispatch: Fn(
            hyper::Request<Incoming>,
            Arc<Route>,
            Arc<Scope>,
            Arc<Checked>,
            std::net::SocketAddr,
        ) -> Work
        + Copy
        + Send
        + Sync
        + 'static,
    Work: Future<Output = Result<hyper::Response<B>, Infallible>> + Send + 'static,
    B: Body<Data = bytes::Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let limits = Arc::new(limits.check()?);
    let acceptor = tls.map(|tls| tls.acceptor(limits.http2.is_some()));
    let route = Arc::new(route);
    scope
        .within(async |scope| {
            let connections = stream::try_unfold((), |()| async {
                match listener.accept_tcp().await {
                    Ok(connection) => Ok(Some((connection, ()))),
                    Err(_) if listener.is_closed() => Ok(None),
                    Err(error) => Err(error),
                }
            });
            connections
                .try_for_each_concurrent(limits.connections, |(stream, peer)| {
                    let (route, limits, listener, acceptor) = (
                        route.clone(),
                        limits.clone(),
                        listener.clone(),
                        acceptor.clone(),
                    );
                    let task = scope.spawn(move |scope| async move {
                        let scope = Arc::new(scope);
                        let result = async {
                            stream.set_nodelay(true)?;
                            if let Some(acceptor) = acceptor {
                                let stream =
                                    tokio::time::timeout(limits.timeout, acceptor.accept(stream))
                                        .await
                                        .map_err(|_| {
                                            io::Error::new(
                                                io::ErrorKind::TimedOut,
                                                "TLS handshake timed out",
                                            )
                                        })??;
                                if limits.http2.is_some()
                                    && stream.get_ref().1.alpn_protocol() != Some(b"h2")
                                {
                                    return Err(invalid("TLS peer did not negotiate h2"));
                                }
                                connection(stream, scope, route, &listener, limits, dispatch, peer)
                                    .await
                            } else {
                                connection(stream, scope, route, &listener, limits, dispatch, peer)
                                    .await
                            }
                        }
                        .await;
                        if let Err(error) = result {
                            super::service::log("connection", &error.to_string());
                        }
                    });
                    async move {
                        task.map_err(|error| {
                            io::Error::other(format!("HTTP connection task: {error:?}"))
                        })?
                        .await
                        .map_err(|error| {
                            io::Error::other(format!("HTTP connection task: {error:?}"))
                        })
                    }
                })
                .await
        })
        .await
}

async fn connection<Io, Route, Dispatch, Work, B>(
    stream: Io,
    scope: Arc<Scope>,
    route: Arc<Route>,
    listener: &Listener,
    limits: Arc<Checked>,
    dispatch: Dispatch,
    peer: std::net::SocketAddr,
) -> io::Result<()>
where
    Io: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    Route: Send + Sync + 'static,
    Dispatch: Fn(
            hyper::Request<Incoming>,
            Arc<Route>,
            Arc<Scope>,
            Arc<Checked>,
            std::net::SocketAddr,
        ) -> Work
        + Copy
        + Send
        + Sync
        + 'static,
    Work: Future<Output = Result<hyper::Response<B>, Infallible>> + Send + 'static,
    B: Body<Data = bytes::Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let stopped = CancellationToken::new();
    // 正常退出也停止协议子任务；Scope 随后等待真实析构，不留下后台路由。
    let _guard = stopped.clone().drop_guard();
    let executor = Executor {
        scope: scope.clone(),
        stopped,
    };
    let settings = limits.clone();
    let connection_scope = scope.clone();
    let service = service_fn(move |request| {
        dispatch(
            request,
            route.clone(),
            scope.clone(),
            settings.clone(),
            peer,
        )
    });
    let stream = TokioIo::new(stream);
    if let Some(h2) = &limits.http2 {
        let mut builder = hyper::server::conn::http2::Builder::new(executor);
        builder
            .initial_stream_window_size(h2.stream_window_bytes as u32)
            .initial_connection_window_size(h2.connection_window_bytes as u32)
            .adaptive_window(false)
            .max_concurrent_streams(h2.streams as u32)
            .max_header_list_size(limits.headers as u32)
            .max_frame_size(16384)
            .max_send_buf_size(16384);
        let connection = builder.serve_connection(stream, service);
        tokio::pin!(connection);
        tokio::select! {
            result = &mut connection => return result.map_err(io::Error::other),
            () = listener.closed() => connection.as_mut().graceful_shutdown(),
        }
        connection.await.map_err(io::Error::other)
    } else {
        let mut builder = hyper::server::conn::http1::Builder::new();
        builder
            .timer(TokioTimer::new())
            .header_read_timeout(limits.timeout)
            .max_buf_size(limits.headers);
        let connection = builder.serve_connection(stream, service).with_upgrades();
        tokio::pin!(connection);
        let result = tokio::select! {
            result = &mut connection => result,
            () = listener.closed() => {
                connection.as_mut().graceful_shutdown();
                connection.await
            },
        };
        if result.is_ok() {
            connection_scope.drain().await;
        }
        result.map_err(io::Error::other)
    }
}

#[derive(Clone)]
struct Executor {
    scope: Arc<Scope>,
    stopped: CancellationToken,
}
impl<F> hyper::rt::Executor<F> for Executor
where
    F: Future<Output = ()> + Send + 'static,
{
    fn execute(&self, work: F) {
        let stopped = self.stopped.clone();
        self.scope.track_resource(async move {
            tokio::select! {
                biased;
                () = stopped.cancelled() => {},
                () = work => {},
            }
        });
    }
}

/// 上传入口先验证请求头并鉴权，再消费 Incoming；连接和任务责任与普通 HTTP 相同。
#[cfg(feature = "upload")]
pub(crate) async fn serve_upload<Route, Work>(
    scope: &Scope,
    route: Route,
    listener: &Listener,
    limits: &Limits,
    tls: Option<&ServerTls>,
) -> io::Result<()>
where
    Route: Fn(IncomingRequest, super::Body, Arc<Scope>, std::net::SocketAddr) -> Work
        + Send
        + Sync
        + 'static,
    Work: Future<Output = Result<Response, String>> + Send + 'static,
{
    serve_dispatch(
        scope,
        route,
        listener,
        limits,
        tls,
        super::service::respond_upload::<_, _>,
    )
    .await
}
