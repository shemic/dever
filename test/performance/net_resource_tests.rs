use super::*;

fn run(work: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(work)
}
#[test]
fn closes_all_aliases_pending_and_queued_reads_and_releases_socket() {
    run(async {
        let (client, server) = pair().await.unwrap();
        let alias = server.clone();
        let mut active = std::pin::pin!(server.read(1));
        let mut queued = std::pin::pin!(alias.read(1));
        assert!(futures_util::poll!(&mut active).is_pending());
        assert!(futures_util::poll!(&mut queued).is_pending());
        alias.close().unwrap();
        for result in [active.await, queued.await, server.read(1).await] {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);
        }
        assert!(alias.0.stream.read().unwrap().is_none());
        assert!(client.read(1).await.unwrap().is_none());
        assert!(server.close().is_err());
    });
}
#[test]
fn cancelled_reads_release_the_direction_and_timeout_keeps_the_socket_usable() {
    run(async {
        let (client, server) = pair().await.unwrap();
        {
            let mut pending = std::pin::pin!(server.read(1));
            assert!(futures_util::poll!(&mut pending).is_pending());
        }
        assert_eq!(server.0.reader.available_permits(), 1);
        server.timeout(10).unwrap();
        assert_eq!(
            server.read(1).await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        client.write(b"x").await.unwrap();
        assert_eq!(server.read(1).await.unwrap().unwrap().as_ref(), b"x");
        assert!(server.timeout(0).is_err());
        assert!(server.read(0).await.is_err());
        client.close().unwrap();
        server.close().unwrap();
    });
}
#[test]
fn cancelling_a_partial_write_closes_aliases_and_wakes_the_queued_writer() {
    run(async {
        let (client, server) = pair().await.unwrap();
        let alias = client.clone();
        let data = vec![7u8; 16 * 1024 * 1024];
        let mut queued = std::pin::pin!(alias.write(b"later"));
        {
            let mut pending = std::pin::pin!(client.write(&data));
            assert!(futures_util::poll!(&mut pending).is_pending());
            assert!(futures_util::poll!(&mut queued).is_pending());
        }
        assert_eq!(
            queued.await.unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        assert!(client.0.stream.read().unwrap().is_none());
        assert!(client.write(b"after").await.is_err());
        server.close().unwrap();
    });
}
#[test]
fn successful_transfer_checks_every_dynamic_byte_and_count() {
    run(async {
        assert_eq!(measure(1024, None).await.unwrap(), 1024);
    });
}
