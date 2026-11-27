//! 同资源责任的纯回显服务：不构造 Dever DTO，不加入业务无用途的复制。
use super::*;
use futures_util::{TryStreamExt, stream};
use hyper::{StatusCode, service::service_fn};
use std::convert::Infallible;
use tokio::net::TcpListener;

pub(super) async fn serve(
    listener: TcpListener,
    stop: CancellationToken,
    owner: Owner,
) -> io::Result<()> {
    let accepted = stream::try_unfold((), |()| async {
        tokio::select! {
            biased;
            () = stop.cancelled() => Ok(None),
            () = owner.cancel.cancelled() => Ok(None),
            result = listener.accept() => result.map(|(stream, _)| Some((stream, ()))),
        }
    });
    let result = accepted
        .try_for_each_concurrent(32, |socket| {
            let stopped = stop.clone();
            let group = owner.clone();
            let work = owner.tasks.spawn(async move {
                let connection = async {
                    socket.set_nodelay(true)?;
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder
                        .timer(TokioTimer::new())
                        .header_read_timeout(TIMEOUT)
                        .max_buf_size(8192);
                    let connection =
                        builder.serve_connection(TokioIo::new(socket), service_fn(reply));
                    tokio::pin!(connection);
                    tokio::select! {
                        biased;
                        () = group.cancel.cancelled() => return Ok(()),
                        () = stopped.cancelled() => connection.as_mut().graceful_shutdown(),
                        result = &mut connection => return result.map_err(io::Error::other),
                    }
                    tokio::select! {
                        biased;
                        () = group.cancel.cancelled() => Ok(()),
                        result = &mut connection => result.map_err(io::Error::other),
                    }
                };
                match AssertUnwindSafe(connection).catch_unwind().await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => log("connection", &error.to_string()),
                    Err(fault) => group.faults.lock().unwrap().push(fault),
                }
            });
            async { work.await.map_err(io::Error::other) }
        })
        .await;
    owner.close().await;
    result
}

async fn reply(request: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    let checked = (|| {
        if parts.method == hyper::Method::CONNECT
            || parts.uri.scheme().is_some()
            || parts.uri.authority().is_some()
            || !(parts.uri.path().starts_with('/')
                || (parts.method == hyper::Method::OPTIONS && parts.uri.path() == "*"))
        {
            return Err(io::Error::other("invalid request target"));
        }
        let mut hosts = parts.headers.get_all("host").iter();
        let host = hosts
            .next()
            .ok_or_else(|| io::Error::other("missing host"))?;
        let authority: hyper::http::uri::Authority = host
            .to_str()
            .map_err(io::Error::other)?
            .parse()
            .map_err(io::Error::other)?;
        if hosts.next().is_some() || authority.host().is_empty() || authority.as_str().contains('@')
        {
            return Err(io::Error::other("invalid host"));
        }
        check_headers(
            &parts.headers,
            parts.method.as_str().len() + parts.uri.path_and_query().unwrap().as_str().len() + 16,
        )
    })();
    if let Err(error) = checked {
        return Ok(reject(StatusCode::BAD_REQUEST, &error.to_string()));
    }
    let body = match tokio::time::timeout(TIMEOUT, Limited::new(body, 1048576).collect()).await {
        Ok(Ok(body)) => body,
        Ok(Err(error)) => {
            let status = if error.is::<http_body_util::LengthLimitError>() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return Ok(reject(status, &error.to_string()));
        }
        Err(error) => return Ok(reject(StatusCode::REQUEST_TIMEOUT, &error.to_string())),
    };
    if let Some(trailers) = body.trailers()
        && let Err(error) = check_headers(trailers, 0)
    {
        return Ok(reject(StatusCode::BAD_REQUEST, &error.to_string()));
    }
    // 纯 handler 仍有相同的时限及故障隔离；正文直接移动到响应。
    let response = AssertUnwindSafe(tokio::time::timeout(TIMEOUT, async {
        Response::new(Full::new(body.to_bytes()))
    }))
    .catch_unwind()
    .await;
    Ok(match response {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => reject(StatusCode::GATEWAY_TIMEOUT, &error.to_string()),
        Err(fault) => {
            let message = if let Some(message) = fault.downcast_ref::<String>() {
                message.as_str()
            } else if let Some(message) = fault.downcast_ref::<&str>() {
                message
            } else {
                "non-text handler panic"
            };
            reject(StatusCode::INTERNAL_SERVER_ERROR, message)
        }
    })
}
fn log(stage: &str, message: &str) {
    eprintln!(
        "{}",
        serde_json::json!({"event": "http_error", "stage": stage, "message": message})
    );
}
fn reject(status: StatusCode, reason: &str) -> Response<Full<Bytes>> {
    log("request", reason);
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    response
}
