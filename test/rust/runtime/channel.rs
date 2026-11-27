use dever_runtime::channel::Channel;
use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

fn pending<T>(value: std::pin::Pin<&mut impl Future<Output = T>>) {
    assert!(matches!(
        value.poll(&mut Context::from_waker(Waker::noop())),
        Poll::Pending
    ));
}

#[tokio::test]
async fn channel_close_wakes_waiters_and_drains_shared_fifo() {
    assert!(Channel::<i64>::new(0).is_err());
    assert!(Channel::<i64>::new(65537).is_err());
    let channel = Channel::new(1).unwrap();
    let alias = channel.clone();
    channel.send(7).await.unwrap();
    let mut send = pin!(alias.send(8));
    pending(send.as_mut());
    channel.close();
    alias.close();
    assert_eq!(send.await.unwrap_err().0, 8);
    assert_eq!(alias.receive().await.ok(), Some(7));
    assert!(channel.receive().await.is_err());
    let empty = Channel::<i64>::new(1).unwrap();
    let mut receive = pin!(empty.receive());
    pending(receive.as_mut());
    empty.close();
    assert!(receive.await.is_err());
}

#[tokio::test]
async fn channel_cancelled_send_and_receive_do_not_consume_capacity_or_messages() {
    let channel = Channel::new(1).unwrap();
    let payload = Arc::new(7);
    channel.send(payload.clone()).await.unwrap();
    {
        let mut send = pin!(channel.send(payload.clone()));
        pending(send.as_mut());
        assert_eq!(Arc::strong_count(&payload), 3);
    }
    assert_eq!(Arc::strong_count(&payload), 2);
    assert_eq!(*channel.receive().await.unwrap(), 7);
    {
        let mut receive = pin!(channel.receive());
        pending(receive.as_mut());
    }
    channel.send(payload.clone()).await.unwrap();
    assert_eq!(*channel.receive().await.unwrap(), 7);
    assert_eq!(Arc::strong_count(&payload), 1);
}

#[tokio::test]
async fn channel_multiple_producers_and_receivers_deliver_each_value_once() {
    let channel = Channel::new(3).unwrap();
    let mut producers = Vec::new();
    for producer in 0..4 {
        let channel = channel.clone();
        producers.push(tokio::spawn(async move {
            for index in 0..1000 {
                channel.send(producer * 1000 + index).await.unwrap();
            }
        }));
    }
    let mut consumers = Vec::new();
    for _ in 0..3 {
        let channel = channel.clone();
        consumers.push(tokio::spawn(async move {
            let mut values = Vec::new();
            while let Ok(value) = channel.receive().await {
                values.push(value);
            }
            values
        }));
    }
    for producer in producers {
        producer.await.unwrap();
    }
    channel.close();
    let mut values = Vec::new();
    for consumer in consumers {
        values.extend(consumer.await.unwrap());
    }
    values.sort_unstable();
    assert_eq!(values, (0..4000).collect::<Vec<_>>());
}

#[tokio::test]
async fn channel_drops_buffer_only_after_last_alias() {
    let payload = Arc::new(7);
    let channel = Channel::new(1).unwrap();
    let alias = channel.clone();
    channel.send(payload.clone()).await.unwrap();
    drop(channel);
    assert_eq!(Arc::strong_count(&payload), 2);
    drop(alias);
    assert_eq!(Arc::strong_count(&payload), 1);
}
