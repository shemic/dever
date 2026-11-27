//! 单次共享游标；仅在拉取时推进源，关闭和取消释放生产者而不关闭外部通道。
use crate::channel::Channel;
use futures_util::{Stream, stream, task::AtomicWaker};
use std::{
    fmt,
    future::poll_fn,
    pin::Pin,
    sync::{Arc, Mutex},
    task::Poll,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Period,
    Overflow,
}

type Producer<T, E> = Pin<Box<dyn Stream<Item = Result<T, E>> + Send>>;

pub struct AsyncStream<T, E = Error>(Arc<Shared<T, E>>);
struct Shared<T, E> {
    producer: Mutex<Option<Producer<T, E>>>,
    pulling: tokio::sync::Mutex<()>,
    wake: AtomicWaker,
}

impl<T, E> Clone for AsyncStream<T, E> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T, E> fmt::Debug for AsyncStream<T, E> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("AsyncStream")
    }
}

impl<T, E> AsyncStream<T, E> {
    pub fn new(producer: impl Stream<Item = Result<T, E>> + Send + 'static) -> Self {
        Self(Arc::new(Shared {
            producer: Mutex::new(Some(Box::pin(producer))),
            pulling: tokio::sync::Mutex::new(()),
            wake: AtomicWaker::new(),
        }))
    }

    pub async fn next(&self) -> Result<Option<T>, E> {
        // 异步锁串行化整次拉取；同步锁只覆盖 poll，使 close 能立即取走挂起源。
        let _pull = self.0.pulling.lock().await;
        poll_fn(|cx| {
            let mut producer = self.0.producer.lock().unwrap();
            let value = match producer.as_mut() {
                None => return Poll::Ready(Ok(None)),
                Some(source) => source.as_mut().poll_next(cx),
            };
            match value {
                Poll::Pending => {
                    // 与 close 共用短锁，避免关闭发生在检查源与登记唤醒之间。
                    self.0.wake.register(cx.waker());
                    Poll::Pending
                }
                Poll::Ready(value) => {
                    if matches!(value, None | Some(Err(_))) {
                        producer.take();
                    }
                    self.0.wake.take();
                    Poll::Ready(value.transpose())
                }
            }
        })
        .await
    }

    pub fn close(&self) {
        // poll 的原始 panic 仍向上传播；中毒锁仅允许取走资源，不能继续消费。
        let producer = {
            let mut source = self
                .0
                .producer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let producer = source.take();
            // 源已移走，后续别名只读到结束，不再次报告同一个 poll 故障。
            self.0.producer.clear_poison();
            producer
        };
        self.0.wake.wake();
        drop(producer);
    }

    pub fn close_on_drop(&self) -> CloseOnDrop<'_, T, E> {
        CloseOnDrop(self)
    }
}

pub struct CloseOnDrop<'a, T, E>(&'a AsyncStream<T, E>);
impl<T, E> Drop for CloseOnDrop<'_, T, E> {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl<T: Send + 'static, E: Send + 'static> AsyncStream<T, E> {
    pub fn values(values: impl IntoIterator<Item = T, IntoIter: Send + 'static>) -> Self {
        Self::new(stream::iter(values.into_iter().map(Ok)))
    }

    pub fn channel(channel: Channel<T>) -> Self {
        Self::new(stream::unfold(channel, |channel| async move {
            channel
                .receive()
                .await
                .ok()
                .map(|value| (Ok(value), channel))
        }))
    }
}

impl AsyncStream<i64> {
    pub fn ticks(millis: i64) -> Result<Self, Error> {
        if millis <= 0 {
            return Err(Error::Period);
        }
        let period = Duration::from_millis(millis as u64);
        let start = Instant::now().checked_add(period).ok_or(Error::Period)?;
        Ok(Self::new(stream::unfold(
            (None, 0i64),
            move |(timer, count)| async move {
                // 创建可以发生在运行时之外；首次消费才注册计时器。
                let mut timer = timer.unwrap_or_else(|| {
                    let mut timer = tokio::time::interval_at(start.into(), period);
                    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    timer
                });
                timer.tick().await;
                match count.checked_add(1) {
                    Some(next) => Some((Ok(next), (Some(timer), next))),
                    None => Some((Err(Error::Overflow), (Some(timer), count))),
                }
            },
        )))
    }
}
