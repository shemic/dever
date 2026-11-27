//! 请求是故障隔离边界：记录真实原因，对客户端只交付协议状态。
use super::{IncomingRequest, Response, limits::Checked, wire};
use crate::task::Scope;
use bytes::Bytes;
use futures_util::FutureExt;
use http_body_util::Full;
use hyper::{StatusCode, body::Incoming};
use std::{convert::Infallible, future::Future, panic::AssertUnwindSafe, sync::Arc};

pub(super) async fn read(
    request: hyper::Request<Incoming>,
    limits: &Checked,
) -> Result<IncomingRequest, (StatusCode, String)> {
    let (parts, body) = request.into_parts();
    let head = wire::incoming(parts, limits)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let body = match tokio::time::timeout(limits.timeout, wire::body(body, limits)).await {
        Ok(Ok(body)) => body,
        Ok(Err(error)) => {
            let status = if error
                .get_ref()
                .is_some_and(|cause| cause.is::<http_body_util::LengthLimitError>())
            {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return Err((status, error.to_string()));
        }
        Err(error) => return Err((StatusCode::REQUEST_TIMEOUT, error.to_string())),
    };
    Ok(IncomingRequest { head, body })
}

pub(super) async fn respond<const SCHEDULED: bool, Route, Work>(
    request: hyper::Request<Incoming>,
    route: Arc<Route>,
    scope: Arc<Scope>,
    limits: Arc<Checked>,
    peer: std::net::SocketAddr,
) -> Result<hyper::Response<Full<Bytes>>, Infallible>
where
    Route: Fn(IncomingRequest, Arc<Scope>, std::net::SocketAddr) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Response, String>> + Send + 'static,
{
    let request = match read(request, &limits).await {
        Ok(request) => request,
        Err((status, error)) => return Ok(reject(status, &error)),
    };
    complete::<SCHEDULED, _, _>(move |scope| route(request, scope, peer), scope, limits).await
}

async fn complete<const SCHEDULED: bool, Route, Work>(
    route: Route,
    scope: Arc<Scope>,
    limits: Arc<Checked>,
) -> Result<hyper::Response<Full<Bytes>>, Infallible>
where
    Route: FnOnce(Arc<Scope>) -> Work + Send + 'static,
    Work: Future<Output = Result<Response, String>> + Send + 'static,
{
    let call = async {
        if SCHEDULED {
            let mut task = match scope.spawn(move |child| route(Arc::new(child))) {
                Ok(task) => task,
                Err(error) => {
                    return Err((
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("HTTP request task: {error:?}"),
                    ));
                }
            };
            match tokio::time::timeout(limits.timeout, &mut task).await {
                Ok(result) => result.map_err(|error| {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("HTTP request task: {error:?}"),
                    )
                })?,
                Err(_) => {
                    // 超时响应前排空后代；迟到的失败仍需留下原始原因。
                    if let Some(Err(error)) = task.stop().await.map_err(|error| {
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            format!("HTTP request task: {error:?}"),
                        )
                    })? {
                        log("handler", &error);
                    }
                    return Err((StatusCode::GATEWAY_TIMEOUT, "HTTP handler timed out".into()));
                }
            }
        } else {
            tokio::time::timeout(limits.timeout, async { route(scope).await })
                .await
                .map_err(|error| (StatusCode::GATEWAY_TIMEOUT, error.to_string()))?
        }
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))
    };
    let response = match AssertUnwindSafe(call).catch_unwind().await {
        Ok(Ok(response)) => match wire::response(response, &limits) {
            Ok(response) => response,
            Err(error) => reject(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
        },
        Ok(Err((status, error))) => reject(status, &error),
        Err(fault) => reject(
            StatusCode::INTERNAL_SERVER_ERROR,
            &crate::wire::task_fault(&fault),
        ),
    };
    Ok(response)
}

pub(super) fn reject(status: StatusCode, reason: &str) -> hyper::Response<Full<Bytes>> {
    log("request", reason);
    let mut response = hyper::Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    response
}

pub(super) fn log(stage: &str, message: &str) {
    // serde 负责转义；协议响应不携带内部故障或业务数据。
    eprintln!(
        "{}",
        serde_json::json!({"event": "http_error", "stage": stage, "message": message})
    );
}

#[cfg(feature = "upload")]
pub(super) async fn respond_upload<Route, Work>(
    request: hyper::Request<Incoming>,
    route: Arc<Route>,
    scope: Arc<Scope>,
    limits: Arc<Checked>,
    peer: std::net::SocketAddr,
) -> Result<hyper::Response<Full<Bytes>>, Infallible>
where
    Route: Fn(IncomingRequest, super::Body, Arc<Scope>, std::net::SocketAddr) -> Work
        + Send
        + Sync
        + 'static,
    Work: Future<Output = Result<Response, String>> + Send + 'static,
{
    let (parts, body) = request.into_parts();
    let head = match wire::incoming(parts, &limits) {
        Ok(head) => head,
        Err(error) => return Ok(reject(StatusCode::BAD_REQUEST, &error.to_string())),
    };
    let request = IncomingRequest {
        head,
        body: Bytes::new(),
    };
    let body = super::Body {
        incoming: body,
        limits: limits.clone(),
    };
    complete::<true, _, _>(
        move |scope| route(request, body, scope, peer),
        scope,
        limits,
    )
    .await
}
