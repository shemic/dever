use super::{
    tests::{limits, request},
    *,
};
use crate::{task, tls};
use http_body_util::BodyExt;
use hyper::service::service_fn;
use std::{convert::Infallible, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn input() -> Request {
    Request {
        headers: vec![],
        ..request()
    }
}
fn pool() -> PoolLimits {
    PoolLimits {
        idle_ms: 1000,
        chunk_bytes: 65536,
        read_ms: 1000,
    }
}

#[test]
fn pool_idle_timeout_releases_socket_and_next_call_reconnects() {
    task::run(true, 16, async |scope| {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (closed, idle_closed) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let mut closed = Some(closed);
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = [0; 8192];
                assert!(stream.read(&mut bytes).await.unwrap() > 0);
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .await
                    .unwrap();
                stream.read_to_end(&mut Vec::new()).await.unwrap();
                if let Some(closed) = closed.take() {
                    closed.send(()).unwrap();
                }
            }
        });
        let client = client(
            &origin,
            &tls::system(),
            &limits(false),
            &PoolLimits {
                idle_ms: 20,
                ..pool()
            },
            scope,
        )
        .await
        .unwrap();
        client.request(input()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), idle_closed)
            .await
            .unwrap()
            .unwrap();
        client.request(input()).await.unwrap();
        client.close().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), peer)
            .await
            .unwrap()
            .unwrap();
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn pool_tls_does_not_fall_back_when_the_ca_is_untrusted() {
    task::run(true, 16, async |scope| {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let origin = format!(
            "https://localhost:{}",
            listener.local_addr().unwrap().port()
        );
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let config = tls::server(
                include_bytes!("../../../fixtures/tls/server.pem"),
                include_bytes!("../../../fixtures/tls/server-key.pem"),
            )
            .unwrap();
            assert!(config.acceptor(false).accept(stream).await.is_err());
        });
        let client = client(&origin, &tls::system(), &limits(false), &pool(), scope)
            .await
            .unwrap();
        assert!(
            client
                .request(input())
                .await
                .unwrap_err()
                .to_string()
                .contains("UnknownIssuer")
        );
        client.close().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), peer)
            .await
            .unwrap()
            .unwrap();
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn pool_bounds_parallel_requests_and_reuses_after_timeout() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    task::run(true, 32, async |scope| {
        for http2 in [false, true] {
            let listener = crate::net::listen("127.0.0.1", 0, scope).await.unwrap();
            let origin = format!("http://127.0.0.1:{}", listener.port().unwrap());
            let listening = listener.clone();
            let active = Arc::new(AtomicUsize::new(0));
            let peak = Arc::new(AtomicUsize::new(0));
            let (count, maximum) = (active.clone(), peak.clone());
            let server = scope
                .spawn(move |child| async move {
                    serve::<false, _, _>(
                        &child,
                        move |request, _| {
                            let (active, peak) = (count.clone(), maximum.clone());
                            async move {
                                struct Active(Arc<AtomicUsize>);
                                impl Drop for Active {
                                    fn drop(&mut self) {
                                        self.0.fetch_sub(1, Ordering::SeqCst);
                                    }
                                }
                                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                                peak.fetch_max(current, Ordering::SeqCst);
                                let _guard = Active(active);
                                if request.target == "/wait" {
                                    std::future::pending::<()>().await;
                                }
                                tokio::time::sleep(Duration::from_millis(20)).await;
                                Ok(Response {
                                    status: 200,
                                    headers: vec![],
                                    body: request.body,
                                })
                            }
                        },
                        &listening,
                        &limits(http2),
                        None,
                    )
                    .await
                })
                .unwrap();
            let mut options = limits(http2);
            options.connections = 1;
            if let Some(h2) = &mut options.http2 {
                h2.streams = 2;
            }
            let client = client(&origin, &tls::system(), &options, &pool(), scope)
                .await
                .unwrap();
            let (a, b, c) = tokio::join!(
                client.request(input()),
                client.request(input()),
                client.request(input())
            );
            for response in [a, b, c] {
                assert_eq!(response.unwrap().body, b"hello"[..]);
            }
            assert_eq!(active.load(Ordering::SeqCst), 0);
            assert!(peak.load(Ordering::SeqCst) <= if http2 { 2 } else { 1 });
            client.close().await.unwrap();
            options.timeout_ms = 50;
            let client = super::client(&origin, &tls::system(), &options, &pool(), scope)
                .await
                .unwrap();
            let error = client
                .request(Request {
                    target: "/wait".into(),
                    ..input()
                })
                .await
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            assert_eq!(client.request(input()).await.unwrap().body, b"hello"[..]);
            client.close().await.unwrap();
            listener.close().unwrap();
            server.await.unwrap().unwrap();
            assert_eq!(active.load(Ordering::SeqCst), 0);
        }
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn pool_reuses_one_connection_in_http1_http2_and_verified_tls() {
    task::run(true, 32, async |scope| {
        for secure in [false, true] {
            for http2 in [false, true] {
                let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                let port = listener.local_addr().unwrap().port();
                let origin = format!(
                    "{}://localhost:{port}",
                    if secure { "https" } else { "http" }
                );
                let peer = tokio::spawn(async move {
                    // 只接受一条连接：三次调用成功才能证明真实复用。
                    let (stream, _) = listener.accept().await.unwrap();
                    let service = service_fn(
                        move |request: hyper::Request<hyper::body::Incoming>| async move {
                            assert_eq!(request.headers()["host"], format!("localhost:{port}"));
                            assert_eq!(
                                request.uri().path_and_query().unwrap().as_str(),
                                "/test?q=1"
                            );
                            let body = request.into_body().collect().await.unwrap().to_bytes();
                            Ok::<_, Infallible>(
                                hyper::Response::builder()
                                    .status(201)
                                    .header("x-repeat", "one")
                                    .header("x-repeat", "two")
                                    .body(http_body_util::Full::new(body))
                                    .unwrap(),
                            )
                        },
                    );
                    if secure {
                        let config = tls::server(
                            include_bytes!("../../../fixtures/tls/server.pem"),
                            include_bytes!("../../../fixtures/tls/server-key.pem"),
                        )
                        .unwrap();
                        let stream =
                            TokioIo::new(config.acceptor(http2).accept(stream).await.unwrap());
                        if http2 {
                            hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                                .serve_connection(stream, service)
                                .await
                                .unwrap();
                        } else {
                            hyper::server::conn::http1::Builder::new()
                                .serve_connection(stream, service)
                                .await
                                .unwrap();
                        }
                    } else {
                        let stream = TokioIo::new(stream);
                        if http2 {
                            hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                                .serve_connection(stream, service)
                                .await
                                .unwrap();
                        } else {
                            hyper::server::conn::http1::Builder::new()
                                .serve_connection(stream, service)
                                .await
                                .unwrap();
                        }
                    }
                });
                let tls = tls::client(include_bytes!("../../../fixtures/tls/root.pem")).unwrap();
                let client = client(&origin, &tls, &limits(http2), &pool(), scope)
                    .await
                    .unwrap();
                for value in ["first", "第二次", "last"] {
                    let response = client
                        .request(Request {
                            body: Bytes::copy_from_slice(value.as_bytes()),
                            ..input()
                        })
                        .await
                        .unwrap();
                    assert_eq!(response.status, 201);
                    assert_eq!(response.body, value.as_bytes());
                    assert_eq!(
                        response
                            .headers
                            .iter()
                            .filter(|h| h.name == "x-repeat")
                            .count(),
                        2
                    );
                }
                client.close().await.unwrap();
                assert!(client.close().await.is_err());
                assert_eq!(
                    client.request(input()).await.unwrap_err().kind(),
                    io::ErrorKind::NotConnected
                );
                tokio::time::timeout(Duration::from_secs(2), peer)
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
fn pool_rejects_origin_host_and_limits_and_obeys_owner_scope() {
    task::run(true, 16, async |scope| {
        for origin in [
            "ftp://localhost",
            "http://user@localhost",
            "http://localhost/path",
            "http://localhost?q=1",
            "http://localhost#hidden",
            "http://localhost:65536",
            "http://localhost:",
        ] {
            assert!(
                client(origin, &tls::system(), &limits(false), &pool(), scope)
                    .await
                    .is_err(),
                "{origin}"
            );
        }
        assert!(
            client(
                "http://localhost",
                &tls::system(),
                &limits(false),
                &PoolLimits {
                    idle_ms: 0,
                    ..pool()
                },
                scope
            )
            .await
            .is_err()
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = client(&origin, &tls::system(), &limits(false), &pool(), scope)
            .await
            .unwrap();
        assert!(client.request(request()).await.is_err());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
        client.close().await.unwrap();
        let escaped = scope
            .within(async |child| {
                super::client(&origin, &tls::system(), &limits(false), &pool(), child)
                    .await
                    .unwrap()
            })
            .await;
        assert_eq!(
            escaped.request(input()).await.unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn pool_close_cancels_inflight_and_last_alias_drop_closes_idle_socket() {
    task::run(true, 16, async |scope| {
        for close_pending in [false, true] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let (started, ready) = tokio::sync::oneshot::channel();
            let peer = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buffer = [0; 8192];
                assert!(stream.read(&mut buffer).await.unwrap() > 0);
                if !close_pending { stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap(); }
                started.send(()).unwrap();
                let mut rest = Vec::new();
                stream.read_to_end(&mut rest).await.unwrap();
            });
            let client = client(&origin, &tls::system(), &limits(false), &pool(), scope).await.unwrap();
            if close_pending {
                let mut pending = Box::pin(client.request(input()));
                tokio::select! { result = &mut pending => panic!("response must wait: {result:?}"), _ = ready => {} }
                let alias = client.clone();
                alias.close().await.unwrap();
                assert_eq!(pending.await.unwrap_err().kind(), io::ErrorKind::NotConnected);
            } else {
                client.request(input()).await.unwrap();
                ready.await.unwrap();
                drop(client);
            }
            tokio::time::timeout(Duration::from_secs(2), peer).await.unwrap().unwrap();
        }
        Ok::<_, ()>(())
    }).unwrap().unwrap();
}
