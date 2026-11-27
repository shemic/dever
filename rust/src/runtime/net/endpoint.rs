//! 就绪探测与关闭共用短锁；只在挂起时登记唤醒，不为每次 I/O 建关闭选择器。
use futures_util::task::AtomicWaker;
use std::{
    future::{Future, poll_fn},
    io,
    sync::Mutex,
    task::{Context, Poll, ready},
};

pub(super) struct Endpoint<T>(Mutex<Option<T>>);

impl<T> Endpoint<T> {
    pub fn new(value: T) -> Self {
        Self(Mutex::new(Some(value)))
    }

    pub fn with<R>(&self, call: impl FnOnce(&T) -> io::Result<R>) -> io::Result<R> {
        let state = self.0.lock().unwrap();
        call(state.as_ref().ok_or_else(closed)?)
    }

    pub fn close(&self) -> io::Result<()> {
        let value = self.0.lock().unwrap().take();
        drop(value.ok_or_else(closed)?);
        Ok(())
    }

    pub async fn wait<R>(
        &self,
        direction: &tokio::sync::Semaphore,
        waker: &AtomicWaker,
        operation: impl FnMut(&mut T, &mut Context<'_>) -> Poll<io::Result<R>>,
    ) -> io::Result<R> {
        let mut acquire = std::pin::pin!(direction.acquire());
        let mut permit = None;
        let mut wake = WakeGuard::new(waker);
        // 闭包先于许可析构：部分写入取消须先关闭连接，再让排队写入取得许可。
        let mut operation = operation;
        poll_fn(|cx| {
            let mut state = self.0.lock().unwrap();
            let Some(value) = state.as_mut() else {
                return Poll::Ready(Err(closed()));
            };
            if permit.is_none() && direction.available_permits() == 0 {
                permit = Some(ready!(acquire.as_mut().poll(cx)).map_err(|_| closed())?);
            }
            let result = operation(value, cx);
            if result.is_pending() {
                // 同向获取许可均在此短锁内；立即完成不占用跨挂起许可。
                if permit.is_none() {
                    permit = Some(
                        direction
                            .try_acquire()
                            .expect("direction available under endpoint lock"),
                    );
                }
                wake.waker.register(cx.waker());
                wake.registered = true;
            }
            result
        })
        .await
    }
}

/// 在归还方向许可之前移走 Waker，取消的调用不保留旧任务，也不擦除下一调用。
struct WakeGuard<'a> {
    waker: &'a AtomicWaker,
    registered: bool,
}
impl<'a> WakeGuard<'a> {
    pub fn new(waker: &'a AtomicWaker) -> Self {
        Self {
            waker,
            registered: false,
        }
    }
}
impl Drop for WakeGuard<'_> {
    fn drop(&mut self) {
        if self.registered {
            self.waker.take();
        }
    }
}

pub(super) fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "resource is closed")
}
