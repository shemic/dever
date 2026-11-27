//! 句柄只消费一次；取消等待期间仍持有句柄，析构不能把任务遗留到后台。
use std::{
    any::Any,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};
use tokio::task::JoinHandle;
use tokio_util::{sync::CancellationToken, task::task_tracker::TaskTrackerToken};

pub type Fault = Box<dyn Any + Send + 'static>;

#[derive(Debug)]
pub enum RunError<E> {
    Business {
        error: E,
        additional: Vec<Fault>,
    },
    Fault {
        primary: Fault,
        additional: Vec<Fault>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Capacity,
    Cancelled,
    InvalidTimeout,
    InvalidGroupLimit,
    GroupClosed,
}

#[derive(Clone)]
pub(super) struct Panic(Arc<Mutex<Option<Fault>>>);

impl Panic {
    pub(super) fn new(value: Fault) -> Self {
        Self(Arc::new(Mutex::new(Some(value))))
    }
    pub(super) fn take(&self) -> Option<Fault> {
        self.0.lock().unwrap().take()
    }
}

// 完成状态只可能成功、故障或取消；提交/参数错误不进入任务结果。
pub(super) type Completion<T> = (Result<Result<T, Panic>, ()>, TaskTrackerToken);

pub struct Task<T> {
    pub(super) result: JoinHandle<Completion<T>>,
    pub(super) cancel: Option<CancellationToken>,
}

impl<T> Task<T> {
    #[cfg(feature = "database")]
    pub(crate) fn cancellation(&self) -> Option<CancellationToken> {
        self.cancel.clone()
    }

    pub fn cancel(&self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        } else {
            self.result.abort();
        }
    }

    /// Task 自身就是等待 future，不再增加一层 async 状态。
    pub fn wait(self) -> Self {
        self
    }

    // 小适配器直接展开到等待/选择处，避免每次就绪多一次调用。
    #[inline(always)]
    fn completed(result: Result<Completion<T>, tokio::task::JoinError>) -> Result<T, Error> {
        match result {
            Ok((Ok(Ok(value)), _tracking)) => Ok(value),
            Ok((Ok(Err(fault)), _tracking)) => {
                std::panic::resume_unwind(fault.take().expect("fault belongs to the waiting task"))
            }
            Ok((Err(()), _tracking)) => Err(Error::Cancelled),
            Err(error) if error.is_cancelled() => Err(Error::Cancelled),
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }

    /// 取消已完成的任务仍交付原结果，调用方不能用 stop 抹掉已发生的业务失败。
    pub async fn stop(self) -> Result<Option<T>, Error> {
        self.cancel();
        match self.wait().await {
            Ok(value) => Ok(Some(value)),
            Err(Error::Cancelled) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl<T> Future for Task<T> {
    type Output = Result<T, Error>;

    #[inline(always)]
    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.result)
            .poll(context)
            .map(Self::completed)
    }
}

pub enum Timed<T> {
    Ready(T),
    Expired(Option<T>),
}

impl<T> Task<T> {
    pub async fn timeout(mut self, millis: i64) -> Result<Timed<T>, Error> {
        if millis <= 0 {
            return Err(Error::InvalidTimeout);
        }
        let deadline = tokio::time::Instant::now()
            .checked_add(std::time::Duration::from_millis(millis as u64))
            .ok_or(Error::InvalidTimeout)?;
        match tokio::time::timeout_at(deadline, &mut self).await {
            Ok(value) => value.map(Timed::Ready),
            Err(_) => self.stop().await.map(Timed::Expired),
        }
    }
}
