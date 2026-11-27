use super::{
    tests::{limits, request},
    *,
};
use crate::{net, stream::AsyncStream, task, tls};
use std::{sync::Arc, time::Duration};

fn live() -> LiveLimits {
    LiveLimits {
        chunk_bytes: 128,
        idle_ms: 80,
        heartbeat_ms: 20,
    }
}

#[test]
fn live_preserves_stream_errors_and_sse_heartbeat_on_both_protocols() {
    task::run(true, 32, async |scope| {
        for http2 in [false, true] {
            let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
            let port = listener.port().unwrap();
            let active = listener.clone();
            let server = scope.spawn(move |child| async move {
                serve_live(&child, |request, reply, _| async move {
                    match request.target.as_str() {
                        "/panic" => panic!("live original panic"),
                        "/missing" => return Ok(()),
                        "/sse" => {
                            reply.start_sse(vec![]).await.map_err(|e| e.to_string())?;
                            // SSE 使用心跳，不受普通流 idle 限制。
                            tokio::time::sleep(Duration::from_millis(160)).await;
                            reply.send_event(Event { event: "message".into(), data: "one\r\ntwo\rthree\nfour".into(), id: Some("7".into()), retry_ms: Some(500) }).await.map_err(|e| e.to_string())?;
                        }
                        target => {
                            reply.start(200, vec![]).await.map_err(|e| e.to_string())?;
                            reply.write(Bytes::from_static(b"part")).await.map_err(|e| e.to_string())?;
                            match target {
                                "/failure" => return Err("original stream failure".into()),
                                "/unfinished" => return Ok(()),
                                "/idle" => std::future::pending::<()>().await,
                                _ => {},
                            }
                        }
                    }
                    reply.finish().await.map_err(|e| e.to_string())
                }, &active, &limits(http2), &live(), None).await
            }).unwrap();
            for target in ["/panic", "/missing"] {
                let response = send("127.0.0.1", port, Request { target: target.into(), ..request() }, &limits(http2)).await.unwrap();
                assert_eq!(response.status, 500);
                assert!(response.body.is_empty());
            }
            for target in ["/failure", "/unfinished", "/idle"] {
                let response = send("127.0.0.1", port, Request { target: target.into(), ..request() }, &limits(http2)).await;
                assert!(response.is_err(), "{http2} {target}: {response:?}");
            }
            let response = send("127.0.0.1", port, Request { target: "/sse".into(), ..request() }, &limits(http2)).await.unwrap();
            let body = std::str::from_utf8(&response.body).unwrap();
            assert!(body.contains(": heartbeat\n\n"));
            assert!(body.ends_with("event: message\nid: 7\nretry: 500\ndata: one\ndata: two\ndata: three\ndata: four\n\n"), "{body}");
            listener.close().unwrap();
            tokio::time::timeout(Duration::from_secs(2), server).await.unwrap().unwrap().unwrap();
        }
        Ok::<_, ()>(())
    }).unwrap().unwrap();
}

#[test]
fn upload_streams_chunks_and_closes_failed_sources() {
    task::run(true, 32, async |scope| {
        for http2 in [false, true] {
            let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
            let port = listener.port().unwrap();
            let active = listener.clone();
            let server = scope
                .spawn(move |child| async move {
                    serve::<false, _, _>(
                        &child,
                        |request, _| async move {
                            Ok(Response {
                                status: 200,
                                headers: vec![],
                                body: request.body,
                            })
                        },
                        &active,
                        &limits(http2),
                        None,
                    )
                    .await
                })
                .unwrap();
            let client = client(
                &format!("http://127.0.0.1:{port}"),
                &tls::system(),
                &limits(http2),
                &PoolLimits {
                    idle_ms: 1000,
                    chunk_bytes: 3,
                    read_ms: 100,
                },
                scope,
            )
            .await
            .unwrap();
            let source = AsyncStream::values([
                Ok(Bytes::new()),
                Ok(Bytes::from_static(b"abc")),
                Ok(Bytes::from_static(b"def")),
            ]);
            let alias = source.clone();
            let response = client
                .open_stream(
                    StreamRequest {
                        method: "POST".into(),
                        target: "/upload".into(),
                        headers: vec![],
                        body: source,
                    },
                    |value| value,
                    |value| value,
                )
                .await
                .unwrap();
            let mut received = Vec::new();
            while let Some(value) = response.body.next().await.unwrap() {
                received.extend_from_slice(&value.unwrap());
            }
            assert_eq!(received, b"abcdef");
            assert!(alias.next().await.unwrap().is_none());
            for error in [false, true] {
                let source = AsyncStream::values([if error {
                    Err(io::Error::other("original upload error"))
                } else {
                    Ok(Bytes::from_static(b"over-limit"))
                }]);
                let alias = source.clone();
                let response = client
                    .open_stream(
                        StreamRequest {
                            method: "POST".into(),
                            target: "/upload".into(),
                            headers: vec![],
                            body: source,
                        },
                        |value| value,
                        |value| value,
                    )
                    .await;
                assert!(response.is_err(), "{http2}: {response:?}");
                assert!(alias.next().await.unwrap().is_none());
            }
            client.close().await.unwrap();
            listener.close().unwrap();
            server.await.unwrap().unwrap();
        }
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn upload_early_response_and_disconnection_release_pending_sources() {
    use http_body_util::{BodyExt, Full};
    use hyper::service::service_fn;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use tokio::sync::Notify;

    task::run(true, 32, async |scope| {
        for http2 in [false, true] {
            for disconnect in [false, true] {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                let server = tokio::spawn(async move {
                    let (socket, _) = listener.accept().await.unwrap();
                    let read = Arc::new(Notify::new());
                    let received = read.clone();
                    let service =
                        service_fn(move |mut request: hyper::Request<hyper::body::Incoming>| {
                            let received = received.clone();
                            async move {
                                assert_eq!(
                                    request
                                        .body_mut()
                                        .frame()
                                        .await
                                        .unwrap()
                                        .unwrap()
                                        .into_data()
                                        .unwrap(),
                                    b"abc"[..]
                                );
                                received.notify_one();
                                Ok::<_, std::convert::Infallible>(hyper::Response::new(Full::new(
                                    Bytes::from_static(b"early"),
                                )))
                            }
                        });
                    let connection = async {
                        if http2 {
                            hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                                .serve_connection(TokioIo::new(socket), service)
                                .await
                        } else {
                            hyper::server::conn::http1::Builder::new()
                                .serve_connection(TokioIo::new(socket), service)
                                .await
                        }
                    };
                    tokio::select! {
                        result = connection => { let _ = result; }
                        () = read.notified(), if disconnect => {}
                    }
                });
                let client = client(
                    &format!("http://127.0.0.1:{port}"),
                    &tls::system(),
                    &limits(http2),
                    &PoolLimits {
                        idle_ms: 1000,
                        chunk_bytes: 128,
                        read_ms: 5000,
                    },
                    scope,
                )
                .await
                .unwrap();
                let (released, release) = tokio::sync::oneshot::channel::<()>();
                let source = AsyncStream::new(futures_util::stream::unfold(
                    (false, released),
                    |(sent, released)| async move {
                        if sent {
                            std::future::pending::<()>().await;
                        }
                        Some((
                            Ok(Ok::<_, io::Error>(Bytes::from_static(b"abc"))),
                            (true, released),
                        ))
                    },
                ));
                let alias = source.clone();
                let response = client
                    .open_stream(
                        StreamRequest {
                            method: "POST".into(),
                            target: "/".into(),
                            headers: vec![],
                            body: source,
                        },
                        |v| v,
                        |v| v,
                    )
                    .await;
                if disconnect {
                    // 对端关闭与已写响应可能同时发生；两条合法路径都必须释放上传源。
                    if let Ok(response) = response {
                        while let Some(value) = response.body.next().await.unwrap() {
                            if value.is_err() {
                                break;
                            }
                        }
                    }
                } else {
                    let response = response.unwrap();
                    let mut body = Vec::new();
                    while let Some(value) = response.body.next().await.unwrap() {
                        body.extend_from_slice(&value.unwrap());
                    }
                    assert_eq!(body, b"early");
                }
                // sender 析构证明 pending 来源被释放，不能只验证响应返回。
                assert!(
                    tokio::time::timeout(Duration::from_secs(2), release)
                        .await
                        .unwrap()
                        .is_err()
                );
                assert!(alias.next().await.unwrap().is_none());
                let other = client.clone();
                let (first, second) = tokio::join!(client.close(), other.close());
                assert!(first.is_ok());
                assert_eq!(second.unwrap_err().kind(), io::ErrorKind::NotConnected);
                tokio::time::timeout(Duration::from_secs(2), server)
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn live_disconnect_cancels_handler_before_listener_finishes() {
    task::run(true, 32, async |scope| {
        for http2 in [false, true] {
            let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
            let port = listener.port().unwrap();
            let active = listener.clone();
            let (released, release) = tokio::sync::oneshot::channel::<()>();
            let signal = Arc::new(std::sync::Mutex::new(Some(released)));
            let server = scope
                .spawn(move |child| async move {
                    serve_live(
                        &child,
                        move |_, reply, _| {
                            let released = signal.lock().unwrap().take().unwrap();
                            async move {
                                reply.start(200, vec![]).await.unwrap();
                                reply.write(Bytes::from_static(b"part")).await.unwrap();
                                std::future::pending::<()>().await;
                                drop(released);
                                Ok(())
                            }
                        },
                        &active,
                        &limits(http2),
                        &live(),
                        None,
                    )
                    .await
                })
                .unwrap();
            let client = client(
                &format!("http://127.0.0.1:{port}"),
                &tls::system(),
                &limits(http2),
                &PoolLimits {
                    idle_ms: 1000,
                    chunk_bytes: 128,
                    read_ms: 1000,
                },
                scope,
            )
            .await
            .unwrap();
            let response = client
                .open(
                    Request {
                        headers: vec![],
                        ..request()
                    },
                    |v| v,
                )
                .await
                .unwrap();
            assert_eq!(
                response.body.next().await.unwrap().unwrap().unwrap(),
                b"part"[..]
            );
            response.body.close();
            client.close().await.unwrap();
            assert!(
                tokio::time::timeout(Duration::from_secs(2), release)
                    .await
                    .unwrap()
                    .is_err()
            );
            listener.close().unwrap();
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        }
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}
