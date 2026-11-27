//! 流式响应与普通响应共用监听、TLS、协议限额和连接归属。
use super::{body, *};
use crate::{net::Listener, task::Scope, tls::ServerTls};
use http_body_util::Either;
use hyper::{StatusCode, body::Incoming};
use std::{convert::Infallible, future::Future};

pub async fn serve_live<Route, Work>(
    scope: &Scope,
    route: Route,
    listener: &Listener,
    limits: &super::super::Limits,
    live: &LiveLimits,
    tls: Option<&ServerTls>,
) -> io::Result<()>
where
    Route: Fn(Request, HttpReply, Arc<Scope>) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<(), String>> + Send + 'static,
{
    let live = live.check()?;
    super::super::server::serve_dispatch(
        scope,
        route,
        listener,
        limits,
        tls,
        move |request, route, scope, limits, _peer| respond(request, route, scope, limits, live),
    )
    .await
}

async fn respond<Route, Work>(
    mut request: hyper::Request<Incoming>,
    route: Arc<Route>,
    scope: Arc<Scope>,
    limits: Arc<Checked>,
    live: Live,
) -> Result<hyper::Response<Either<http_body_util::Full<Bytes>, body::Body>>, Infallible>
where
    Route: Fn(Request, HttpReply, Arc<Scope>) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<(), String>> + Send + 'static,
{
    let mut upgrade = request
        .headers()
        .contains_key("upgrade")
        .then(|| super::super::websocket::Upgrade::new(&mut request));
    let request = match service::read(request, &limits).await {
        Ok(request) => request,
        Err((status, error)) => return Ok(service::reject(status, &error).map(Either::Left)),
    };
    if !request.body.is_empty()
        && let Some(upgrade) = &mut upgrade
    {
        upgrade.response = Err(invalid("WebSocket request body must be empty"));
    }
    let (reply, mut head) = HttpReply::new(limits.clone(), live, upgrade);
    let writer = reply.clone();
    let mut task = match scope.spawn(move |child| async move {
        let _guard = writer.guard();
        route(request.into_value(), writer.clone(), Arc::new(child)).await?;
        writer.returned().await.map_err(|error| error.to_string())
    }) {
        Ok(task) => task,
        Err(error) => {
            return Ok(service::reject(
                StatusCode::SERVICE_UNAVAILABLE,
                &format!("HTTP request task: {error:?}"),
            )
            .map(Either::Left));
        }
    };
    let opening = tokio::time::timeout(limits.timeout, async {
        tokio::select! {
            biased;
            result = &mut head => result.map(|head| (head, false)).map_err(io::Error::other),
            result = body::completed(&mut task) => {
                result?;
                head.await.map(|head| (head, true)).map_err(io::Error::other)
            }
        }
    })
    .await;
    match opening {
        Ok(Ok((head, done))) => {
            if head.response.status() == StatusCode::SWITCHING_PROTOCOLS {
                // 升级的 handler 属于连接 Scope；HTTP 的空正文析构不能取消 WebSocket。
                if !done {
                    scope.track_resource(async move {
                        if let Err(error) = body::completed(&mut task).await {
                            service::log("websocket", &error.to_string());
                        }
                        reply.cancel();
                    });
                }
                return Ok(head
                    .response
                    .map(|()| Either::Left(http_body_util::Full::new(Bytes::new()))));
            }
            let task = if done { None } else { Some(task) };
            Ok(head
                .response
                .map(|()| Either::Right(body::body(head.content, task, reply, live))))
        }
        result => {
            reply.cancel();
            // 超时时等待真实任务退出，不能留下路由在后台继续写。
            let (status, error) = match result {
                Err(error) => {
                    task.cancel();
                    if let Err(failure) = body::completed(&mut task).await {
                        service::log("handler", &failure.to_string());
                    }
                    (StatusCode::GATEWAY_TIMEOUT, error.to_string())
                }
                Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
                Ok(Ok(_)) => unreachable!(),
            };
            Ok(service::reject(status, &error).map(Either::Left))
        }
    }
}
