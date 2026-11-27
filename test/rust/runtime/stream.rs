use dever_runtime::{
    channel::Channel,
    stream::{AsyncStream, Error},
};
use std::{
    future::Future,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
};

fn pending<T>(value: std::pin::Pin<&mut impl Future<Output = T>>) {
    assert!(matches!(
        value.poll(&mut Context::from_waker(Waker::noop())),
        Poll::Pending
    ));
}

#[tokio::test]
async fn streams_are_lazy_share_cursor_and_close_without_replaying() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let values = AsyncStream::<_>::values((1..=3).inspect(move |_| {
        observed.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let alias = values.clone();
    assert_eq!(values.next().await, Ok(Some(1)));
    assert_eq!(alias.next().await, Ok(Some(2)));
    alias.close();
    assert_eq!(values.next().await, Ok(None));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn stream_close_preserves_null_messages_and_external_channel() {
    let channel = Channel::new(2).unwrap();
    channel.send(None).await.unwrap();
    channel.send(Some(2)).await.unwrap();
    let values = AsyncStream::<_>::channel(channel.clone());
    assert_eq!(values.next().await, Ok(Some(None)));
    values.close();
    assert_eq!(values.next().await, Ok(None));
    assert_eq!(channel.receive().await.unwrap(), Some(2));
    channel.send(Some(3)).await.unwrap();
    channel.close();
    let remaining = AsyncStream::<_>::channel(channel);
    assert_eq!(remaining.next().await, Ok(Some(Some(3))));
    assert_eq!(remaining.next().await, Ok(None));
}

#[tokio::test]
async fn closing_stream_wakes_active_and_queued_pulls() {
    let values = AsyncStream::<_>::channel(Channel::<i64>::new(1).unwrap());
    let mut first = pin!(values.next());
    let mut second = pin!(values.next());
    pending(first.as_mut());
    pending(second.as_mut());
    values.close();
    assert_eq!(first.await, Ok(None));
    assert_eq!(second.await, Ok(None));
}

#[tokio::test]
async fn close_wakes_a_scheduled_consumer_without_another_source_event() {
    let (entered, ready) = tokio::sync::oneshot::channel();
    let values = AsyncStream::<i64>::new(futures_util::stream::once(async move {
        entered.send(()).unwrap();
        std::future::pending().await
    }));
    let alias = values.clone();
    let consumer = tokio::spawn(async move { alias.next().await });
    ready.await.unwrap();
    values.close();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(1), consumer)
            .await
            .unwrap()
            .unwrap(),
        Ok(None)
    );
}

#[tokio::test]
async fn closing_then_dropping_pending_pull_releases_source_without_another_poll() {
    let owner = Arc::new(7);
    let values = AsyncStream::<_>::new(futures_util::stream::unfold(
        owner.clone(),
        |owner| async move {
            std::future::pending::<()>().await;
            Some((Ok(1), owner))
        },
    ));
    {
        let mut next = pin!(values.next());
        pending(next.as_mut());
        values.close();
        assert_eq!(Arc::strong_count(&owner), 1);
    }
    assert_eq!(Arc::strong_count(&owner), 1);
    assert_eq!(values.next().await, Ok(None));
}

#[tokio::test]
async fn stream_fault_and_consumption_guard_release_source_before_return() {
    let owner = Arc::new(7);
    let values = AsyncStream::<i64>::new(futures_util::stream::unfold(
        owner.clone(),
        |owner| async move { Some((Err(Error::Overflow), owner)) },
    ));
    assert_eq!(values.next().await, Err(Error::Overflow));
    assert_eq!(Arc::strong_count(&owner), 1);
    assert_eq!(values.next().await, Ok(None));
    let values = AsyncStream::<_>::values(vec![owner.clone()]);
    {
        let _consume = values.close_on_drop();
    }
    assert_eq!(Arc::strong_count(&owner), 1);
    assert_eq!(values.next().await, Ok(None));
}

#[test]
fn ticks_start_on_first_pull_and_close_without_waiting_for_deadline() {
    assert!(matches!(AsyncStream::ticks(0), Err(Error::Period)));
    assert!(matches!(AsyncStream::ticks(-1), Err(Error::Period)));
    let values = AsyncStream::ticks(60000).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let mut next = pin!(values.next());
            pending(next.as_mut());
            values.close();
            assert_eq!(next.await, Ok(None));
            let values = AsyncStream::ticks(1).unwrap();
            assert_eq!(values.next().await, Ok(Some(1)));
            assert_eq!(values.next().await, Ok(Some(2)));
        });
}

#[test]
fn concurrent_close_and_pull_cancellation_release_source_with_live_alias() {
    for _ in 0..256 {
        let owner = Arc::new(7);
        let values = AsyncStream::<i64>::new(futures_util::stream::unfold(
            owner.clone(),
            |owner| async move {
                std::future::pending::<()>().await;
                Some((Ok(1), owner))
            },
        ));
        let ready = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut next = pin!(values.next());
                pending(next.as_mut());
                ready.wait();
                // 取消和另一个线程的关闭竞争，之后不再轮询 next。
            });
            ready.wait();
            values.close();
        });
        assert_eq!(Arc::strong_count(&owner), 1);
    }
}

#[test]
fn producer_panic_preserves_original_fault_and_releases_source() {
    let owner = Arc::new(7);
    let held = owner.clone();
    let values = AsyncStream::<i64>::new(futures_util::stream::poll_fn(move |_| {
        std::hint::black_box(&held);
        std::panic::panic_any(42u32);
    }));
    let fault = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _consume = values.close_on_drop();
        let mut next = pin!(values.next());
        pending(next.as_mut());
    }))
    .unwrap_err();
    assert_eq!(fault.downcast_ref::<u32>(), Some(&42));
    assert_eq!(Arc::strong_count(&owner), 1);
    let mut next = pin!(values.next());
    assert_eq!(
        next.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Ok(None))
    );
}
