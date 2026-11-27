use super::*;
use crate::task;
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use std::{
    convert::Infallible,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

pub(super) fn limits(http2: bool) -> Limits {
    Limits {
        header_bytes: 8192,
        body_bytes: 200_000,
        timeout_ms: 1000,
        connections: 32,
        http2: http2.then_some(Http2Limits {
            streams: 16,
            stream_window_bytes: 65535,
            connection_window_bytes: 262144,
        }),
    }
}
pub(super) fn request() -> Request {
    Request {
        method: "POST".into(),
        target: "/test?q=1".into(),
        headers: vec![Header {
            name: "host".into(),
            value: Bytes::from_static(b"localhost"),
        }],
        body: Bytes::from_static(b"hello"),
    }
}

#[test]
fn http2_incoming_reuses_authority_without_weakening_host_rules() {
    let limits = limits(true).check().unwrap();
    for (uri, hosts, valid) in [
        ("http://localhost/test?q=1", vec![], true),
        ("http://localhost/test?q=1", vec!["LOCALHOST"], true),
        (
            "http://localhost/test?q=1",
            vec!["localhost", "localhost"],
            false,
        ),
        ("http://localhost/test?q=1", vec!["other"], false),
        ("http://user@localhost/test?q=1", vec![], false),
        (
            "http://user@localhost/test?q=1",
            vec!["user@localhost"],
            false,
        ),
        ("/test?q=1", vec!["localhost"], false),
    ] {
        let mut request = hyper::Request::builder()
            .uri(uri)
            .version(hyper::Version::HTTP_2);
        for host in hosts {
            request = request.header("Host", host);
        }
        let (parts, ()) = request.body(()).unwrap().into_parts();
        let result = wire::incoming(parts, &limits);
        assert_eq!(result.is_ok(), valid, "{uri}: {:?}", result.as_ref().err());
        if let Ok(head) = result {
            assert_eq!(head.target.as_str(), "/test?q=1");
            #[cfg(feature = "auth")]
            assert_eq!(head.authority.as_str(), "localhost");
            assert!(
                head.headers["host"]
                    .as_bytes()
                    .eq_ignore_ascii_case(b"localhost")
            );
        }
    }
}

#[test]
fn http2_library_rejects_connection_headers_and_runtime_rejects_response_te() {
    task::execute(true, async {
        for (name, value, valid) in [
            ("x-test", "yes", true),
            ("connection", "close", false),
            ("keep-alive", "timeout=5", false),
            ("te", "trailers", false),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = i64::from(listener.local_addr().unwrap().port());
            let (done, wait) = tokio::sync::oneshot::channel();
            let peer = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut preface = [0; 24];
                stream.read_exact(&mut preface).await.unwrap();
                assert_eq!(&preface, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
                stream
                    .write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0])
                    .await
                    .unwrap();
                // 读取真实请求后再回复；手写非法帧避免发送库先剔除待测协议头。
                loop {
                    let mut frame = [0; 9];
                    stream.read_exact(&mut frame).await.unwrap();
                    let len = u32::from_be_bytes([0, frame[0], frame[1], frame[2]]);
                    let mut payload = vec![0; len as usize];
                    stream.read_exact(&mut payload).await.unwrap();
                    if frame[3] == 1 {
                        break;
                    }
                }
                // HPACK: 索引 :status=200，后接一个不索引的字面量字段。
                let mut headers = vec![0x88, 0, name.len() as u8];
                headers.extend_from_slice(name.as_bytes());
                headers.push(value.len() as u8);
                headers.extend_from_slice(value.as_bytes());
                let mut reply = vec![0, 0, headers.len() as u8, 1, 5, 0, 0, 0, 1];
                reply.extend(headers);
                stream.write_all(&reply).await.unwrap();
                // 保持连接，不能把对端提前断开造成的失败误当协议校验成功。
                wait.await.unwrap();
            });
            let result = send("127.0.0.1", port, request(), &limits(true)).await;
            done.send(()).unwrap();
            peer.await.unwrap();
            if valid {
                assert_eq!(result.unwrap().status, 200);
            } else {
                let error = result.unwrap_err();
                assert_ne!(error.kind(), io::ErrorKind::TimedOut);
                if name == "te" {
                    assert_eq!(error.to_string(), "invalid HTTP/2 connection header");
                }
            }
        }
    })
    .unwrap();
}

#[test]
fn http_round_trips_both_protocols_and_preserves_headers_and_bytes() {
    task::execute(true, async {
        for http2 in [false, true] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let peer = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let service = service_fn(
                    |request: hyper::Request<hyper::body::Incoming>| async move {
                        assert_eq!(request.method(), "POST");
                        assert_eq!(
                            request.uri().path_and_query().unwrap().as_str(),
                            "/test?q=1"
                        );
                        let body = request.into_body().collect().await.unwrap().to_bytes();
                        assert_eq!(body, Bytes::from(vec![42; 100_000]));
                        let response = hyper::Response::builder()
                            .status(202)
                            .header("x-repeat", "one")
                            .header("x-repeat", "two")
                            .header("x-binary", &[128u8][..])
                            .body(Full::new(body))
                            .unwrap();
                        Ok::<_, Infallible>(response)
                    },
                );
                if http2 {
                    hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                        .unwrap();
                } else {
                    hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await
                        .unwrap();
                }
            });
            let mut input = request();
            input.body = Bytes::from(vec![42; 100_000]);
            let response = send("127.0.0.1", i64::from(port), input, &limits(http2))
                .await
                .unwrap();
            assert_eq!(response.status, 202);
            assert_eq!(response.body, Bytes::from(vec![42; 100_000]));
            let repeated: Vec<_> = response
                .headers
                .iter()
                .filter(|h| h.name == "x-repeat")
                .map(|h| h.value.as_ref())
                .collect();
            assert_eq!(repeated, [b"one".as_slice(), b"two".as_slice()]);
            assert!(
                response
                    .headers
                    .iter()
                    .any(|h| h.name == "x-binary" && h.value.as_ref() == [128])
            );
            tokio::time::timeout(Duration::from_secs(1), peer)
                .await
                .unwrap()
                .unwrap();
        }
    })
    .unwrap();
}

#[test]
fn http_cancelling_a_pending_call_closes_the_real_connection() {
    task::execute(true, async {
        for http2 in [false, true] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = i64::from(listener.local_addr().unwrap().port());
            let (started, waiting) = tokio::sync::oneshot::channel();
            let peer = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = [0; 8192];
                assert!(stream.read(&mut bytes).await.unwrap() > 0);
                started.send(()).unwrap();
                let mut remaining = Vec::new();
                stream.read_to_end(&mut remaining).await.unwrap();
            });
            let limits = limits(http2);
            let mut call = Box::pin(send("127.0.0.1", port, request(), &limits));
            tokio::select! {
                result = &mut call => panic!("peer has not responded: {result:?}"),
                ready = waiting => ready.unwrap(),
            }
            drop(call);
            tokio::time::timeout(Duration::from_secs(1), peer)
                .await
                .unwrap()
                .unwrap();
        }
    })
    .unwrap();
}

#[test]
fn http_rejects_invalid_requests_and_limits_before_connecting() {
    task::execute(true, async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = i64::from(listener.local_addr().unwrap().port());
        let base = request();
        let mut cases = Vec::new();
        for target in [
            "/test#fragment",
            "http://localhost/test",
            "localhost:80",
            "*",
        ] {
            cases.push(Request {
                target: target.into(),
                ..base.clone()
            });
        }
        cases.push(Request {
            method: "CONNECT".into(),
            ..base.clone()
        });
        cases.push(Request {
            method: "G ET".into(),
            ..base.clone()
        });
        cases.push(Request {
            headers: vec![],
            ..base.clone()
        });
        let mut repeated = base.clone();
        repeated.headers.push(repeated.headers[0].clone());
        cases.push(repeated);
        for (name, value) in [
            ("content-length", "5"),
            ("upgrade", "websocket"),
            ("x", "a\r\nb"),
            ("x bad", "a"),
            ("host", "a@b"),
        ] {
            let mut input = base.clone();
            input.headers.push(Header {
                name: name.into(),
                value: Bytes::copy_from_slice(value.as_bytes()),
            });
            cases.push(input);
        }
        for input in cases {
            assert!(
                send("127.0.0.1", port, input, &limits(false))
                    .await
                    .is_err()
            );
        }
        for invalid in [
            Limits {
                body_bytes: 4,
                ..limits(false)
            },
            Limits {
                header_bytes: 8191,
                ..limits(false)
            },
            Limits {
                timeout_ms: 0,
                ..limits(false)
            },
            Limits {
                connections: 0,
                ..limits(false)
            },
            Limits {
                body_bytes: -1,
                ..limits(false)
            },
            Limits {
                http2: Some(Http2Limits {
                    streams: 65536,
                    stream_window_bytes: 1,
                    connection_window_bytes: 65535,
                }),
                ..limits(true)
            },
        ] {
            assert!(
                send("127.0.0.1", port, base.clone(), &invalid)
                    .await
                    .is_err()
            );
        }
        let mut h2 = base.clone();
        h2.headers.push(Header {
            name: "connection".into(),
            value: Bytes::from_static(b"close"),
        });
        assert!(send("127.0.0.1", port, h2, &limits(true)).await.is_err());
        assert!(
            send("localhost", port, base.clone(), &limits(false))
                .await
                .is_err()
        );
        assert!(send("127.0.0.1", -1, base, &limits(false)).await.is_err());
        assert!(
            tokio::time::timeout(Duration::from_millis(10), listener.accept())
                .await
                .is_err()
        );
    })
    .unwrap();
}

#[test]
fn http_truncation_limits_and_timeout_are_failures_and_release_the_connection() {
    task::execute(true, async {
        for reply in [
            b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nshort".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n123456789".to_vec(),
            b"HTTP/1.1 205 Reset Content\r\nContent-Length: 1\r\n\r\nx".to_vec(),
            format!(
                "HTTP/1.1 200 OK\r\nX-Large: {}\r\nContent-Length: 0\r\n\r\n",
                "x".repeat(9000)
            )
            .into_bytes(),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = i64::from(listener.local_addr().unwrap().port());
            let peer = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut received = vec![0; 8192];
                assert!(stream.read(&mut received).await.unwrap() > 0);
                stream.write_all(&reply).await.unwrap();
            });
            assert!(
                send(
                    "127.0.0.1",
                    port,
                    request(),
                    &Limits {
                        body_bytes: 8,
                        ..limits(false)
                    }
                )
                .await
                .is_err()
            );
            peer.await.unwrap();
        }
        for http2 in [false, true] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = i64::from(listener.local_addr().unwrap().port());
            let released = Arc::new(AtomicBool::new(false));
            let flag = released.clone();
            let peer = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                struct Active(Arc<AtomicBool>);
                impl Drop for Active {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::SeqCst);
                    }
                }
                let service = service_fn(move |_request| {
                    let active = Active(flag.clone());
                    async move {
                        let _active = active;
                        std::future::pending::<Result<hyper::Response<Full<Bytes>>, Infallible>>()
                            .await
                    }
                });
                if http2 {
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                } else {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                }
            });
            let error = send(
                "127.0.0.1",
                port,
                request(),
                &Limits {
                    timeout_ms: 30,
                    ..limits(http2)
                },
            )
            .await
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            tokio::time::timeout(Duration::from_secs(1), peer)
                .await
                .unwrap()
                .unwrap();
            // HTTP/2 的协议任务由 Hyper 派生；真实连接结束后，取消必须传播到路由。
            tokio::task::yield_now().await;
            assert!(released.load(Ordering::SeqCst));
        }
    })
    .unwrap();
}
