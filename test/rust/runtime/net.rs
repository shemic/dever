use dever_runtime::{
    net::{self, Socket},
    task::{self, Scope},
};
#[path = "net/tls.rs"]
mod tls;
use std::{
    future::{Future, poll_fn},
    io::ErrorKind,
    task::Poll,
};

async fn pair(scope: &Scope) -> (Socket, Socket) {
    let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
    let client = net::connect_timeout("127.0.0.1", listener.port().unwrap(), 1000)
        .await
        .unwrap();
    let server = listener.accept().await.unwrap();
    (client, server)
}

async fn pending(mut future: std::pin::Pin<&mut impl Future>) {
    poll_fn(|cx| {
        assert!(future.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
}

async fn waiting<T: Send + 'static>(
    future: impl Future<Output = T> + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let (started, ready) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut future = std::pin::pin!(future);
        pending(future.as_mut()).await;
        started.send(()).unwrap();
        future.await
    });
    ready.await.unwrap();
    task
}

#[test]
fn dns_bidirectional_io_and_shared_close() {
    task::run(true, 8, async |scope| {
        let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
        let client = net::connect("localhost", listener.port().unwrap(), scope)
            .await
            .unwrap();
        let server = listener.accept().await.unwrap();
        client.write(b"abc").await.unwrap();
        assert_eq!(server.read(2).await.unwrap().unwrap().as_ref(), b"ab");
        assert_eq!(server.read(2).await.unwrap().unwrap().as_ref(), b"c");
        server.write(b"reply").await.unwrap();
        assert_eq!(client.read(5).await.unwrap().unwrap().as_ref(), b"reply");
        client.clone().close().unwrap();
        assert_eq!(
            client.write(b"x").await.unwrap_err().kind(),
            ErrorKind::NotConnected
        );
        assert!(client.read(1).await.is_err());
        assert!(client.close().is_err());
        assert_eq!(server.read(1).await.unwrap(), None);
        listener.close().unwrap();
        assert!(listener.port().is_err());
        for port in [-1, 65536] {
            assert_eq!(
                net::listen("127.0.0.1", port, scope)
                    .await
                    .unwrap_err()
                    .kind(),
                ErrorKind::InvalidInput
            );
        }
        assert!(net::connect_timeout("localhost", 1, 10).await.is_err());
        assert!(net::connect_timeout("127.0.0.1", 1, 0).await.is_err());
        assert!(server.read(0).await.is_err());
        assert!(server.timeout(-1).is_err());
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn ready_reads_yield_to_other_tasks() {
    task::run(true, 8, async |scope| {
        let (client, server) = pair(scope).await;
        client.write(&[7; 4096]).await.unwrap();
        // 首次读取等到就绪；随后缓冲充足，不能依赖 WouldBlock 让出执行权。
        assert_eq!(server.read(1).await.unwrap().unwrap().as_ref(), &[7]);
        let observer = tokio::spawn(async {});
        for _ in 1..4096 {
            assert_eq!(server.read(1).await.unwrap().unwrap().as_ref(), &[7]);
        }
        assert!(observer.is_finished(), "ready reads starved another task");
        observer.await.unwrap();
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn close_wakes_read_lock_waiters_and_accept() {
    task::run(true, 8, async |scope| {
        let (client, _server) = pair(scope).await;
        let first_socket = client.clone();
        let first = waiting(async move { first_socket.read(1).await }).await;
        let second_socket = client.clone();
        let second = waiting(async move { second_socket.read(1).await }).await;
        std::thread::spawn(move || client.close().unwrap())
            .join()
            .unwrap();
        let deadline = std::time::Duration::from_secs(1);
        assert_eq!(
            tokio::time::timeout(deadline, second)
                .await
                .unwrap()
                .unwrap()
                .unwrap_err()
                .kind(),
            ErrorKind::NotConnected
        );
        assert_eq!(
            tokio::time::timeout(deadline, first)
                .await
                .unwrap()
                .unwrap()
                .unwrap_err()
                .kind(),
            ErrorKind::NotConnected
        );
        let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
        let first_listener = listener.clone();
        let accept = waiting(async move { first_listener.accept().await }).await;
        let second_listener = listener.clone();
        let queued = waiting(async move { second_listener.accept().await }).await;
        std::thread::spawn(move || listener.close().unwrap())
            .join()
            .unwrap();
        assert_eq!(
            tokio::time::timeout(deadline, queued)
                .await
                .unwrap()
                .unwrap()
                .unwrap_err()
                .kind(),
            ErrorKind::NotConnected
        );
        assert_eq!(
            tokio::time::timeout(deadline, accept)
                .await
                .unwrap()
                .unwrap()
                .unwrap_err()
                .kind(),
            ErrorKind::NotConnected
        );
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn read_timeout_includes_lock_wait_and_cancel_preserves_future_data() {
    task::run(true, 8, async |scope| {
        let (client, server) = pair(scope).await;
        {
            let mut first = std::pin::pin!(client.read(1));
            pending(first.as_mut()).await;
            client.timeout(10).unwrap();
            assert_eq!(
                client.read(1).await.unwrap_err().kind(),
                ErrorKind::TimedOut
            );
        }
        server.write(b"next").await.unwrap();
        assert_eq!(client.read(4).await.unwrap().unwrap().as_ref(), b"next");
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn cancelling_partial_write_revokes_every_socket_alias() {
    task::run(true, 8, async |scope| {
        let (client, server) = pair(scope).await;
        let bytes = vec![7; 64 * 1024 * 1024];
        let queued;
        {
            let mut write = std::pin::pin!(client.write(&bytes));
            tokio::select! {
                result = &mut write => panic!("large write completed before peer consumed data: {result:?}"),
                received = server.read(1) => assert_eq!(received.unwrap().unwrap().as_ref(), &[7]),
            }
            let next = client.clone();
            queued = waiting(async move { next.write(b"later").await }).await;
        }
        assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(1), queued).await.unwrap().unwrap().unwrap_err().kind(), ErrorKind::NotConnected);
        assert_eq!(client.write(b"later").await.unwrap_err().kind(), ErrorKind::NotConnected);
        let mut count = 1;
        while let Some(chunk) = server.read(65536).await.unwrap() {
            assert!(chunk.iter().all(|byte| *byte == 7));
            count += chunk.len();
        }
        assert!(count > 1 && count < bytes.len());
        Ok::<_, ()>(())
    }).unwrap().unwrap();
}

#[test]
fn streams_are_lazy_terminal_and_preserve_external_resources() {
    task::run(true, 8, async |scope| {
        let (client, server) = pair(scope).await;
        let chunks = server.chunks(2, |value| value).unwrap();
        assert!(server.chunks(0, |value| value).is_err());
        client.write(b"abc").await.unwrap();
        client.close().unwrap();
        let mut bytes = Vec::new();
        while let Some(chunk) = chunks.next().await.unwrap() {
            bytes.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(bytes, b"abc");
        assert_eq!(server.read(1).await.unwrap(), None);
        let failed = server.chunks(1, |value| value).unwrap();
        server.close().unwrap();
        assert!(failed.next().await.unwrap().unwrap().is_err());
        assert!(failed.next().await.unwrap().is_none());
        let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
        let stream = listener.connections(|value| value);
        stream.clone().close();
        assert!(stream.next().await.unwrap().is_none());
        assert!(listener.port().is_ok());
        let failed = listener.connections(|value| value);
        listener.close().unwrap();
        assert!(failed.next().await.unwrap().unwrap().is_err());
        assert!(failed.next().await.unwrap().is_none());
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}
