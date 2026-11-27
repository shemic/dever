//! 只跟踪直接派生的任务；每个任务退出前排空后代，不自建调度队列。
use super::{
    Error, Fault, Task,
    value::{Completion, Panic},
};
use futures_util::FutureExt;
use std::{
    future::Future,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

struct Shared {
    #[cfg(feature = "process")]
    images: OnceLock<crate::process::image::Images>,
    #[cfg(feature = "worker")]
    external: OnceLock<crate::worker::Registry>,
    capacity: Semaphore,
    faults: Mutex<Vec<Panic>>,
    workers: OnceLock<Arc<Semaphore>>,
}

// 许可和故障记录共用一次 Arc 持有；Semaphore 仍负责容量，析构归还一个名额。
pub(crate) struct Permit(Arc<Shared>);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.capacity.add_permits(1);
    }
}

pub struct Scope {
    shared: Arc<Shared>,
    cancel: OnceLock<CancellationToken>,
    tasks: TaskTracker,
}

impl Scope {
    pub(super) fn root(capacity: usize) -> Self {
        Self {
            shared: Arc::new(Shared {
                #[cfg(feature = "process")]
                images: OnceLock::new(),
                #[cfg(feature = "worker")]
                external: OnceLock::new(),
                capacity: Semaphore::new(capacity),
                faults: Mutex::new(Vec::new()),
                workers: OnceLock::new(),
            }),
            cancel: OnceLock::new(),
            tasks: TaskTracker::new(),
        }
    }

    #[cfg(feature = "process")]
    pub(crate) fn images(&self) -> &crate::process::image::Images {
        self.shared.images.get_or_init(Default::default)
    }

    #[cfg(feature = "process")]
    pub(super) async fn close_images(&self) {
        if let Some(images) = self.shared.images.get() {
            let images = std::mem::take(&mut *images.lock().await);
            for error in crate::process::image::close(images).await {
                self.record_cleanup(error);
            }
        }
    }

    #[cfg(feature = "worker")]
    pub(crate) fn external(&self) -> &crate::worker::Registry {
        self.shared
            .external
            .get_or_init(crate::worker::Registry::new)
    }
    #[cfg(feature = "worker")]
    pub(crate) fn resource_token(&self) -> TaskTrackerToken {
        self.tasks.token()
    }
    #[cfg(feature = "worker")]
    pub(super) async fn close_external(&self) {
        if let Some(external) = self.shared.external.get() {
            for error in external.close().await {
                self.record_cleanup(error);
            }
        }
    }

    pub(crate) fn admission(&self) -> Result<Permit, Error> {
        if self.tasks.is_closed()
            || self
                .cancel
                .get()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(Error::Cancelled);
        }
        self.shared
            .capacity
            .try_acquire()
            .map_err(|_| Error::Capacity)?
            .forget();
        Ok(Permit(self.shared.clone()))
    }

    /// 不会再派生工作的调用不创建子 Scope 和取消令牌；取消直接交给 Tokio。
    pub fn spawn_leaf<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Result<Task<T>, Error> {
        let permit = self.admission()?;
        let tracking = self.tasks.token();
        let result = tokio::spawn(AssertUnwindSafe(work).catch_unwind().map(move |result| {
            let result = result.map_err(|fault| permit.0.record(fault));
            drop(permit);
            (Ok(result), tracking)
        }));
        Ok(Task {
            result,
            cancel: None,
        })
    }

    /// 排队阶段可随 future 取消；已经启动的同步工作由 tracker 等待真实退出。
    pub async fn parallel<T: Send + 'static>(
        &self,
        call: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Error> {
        if self.tasks.is_closed()
            || self
                .cancel
                .get()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(Error::Cancelled);
        }
        // 先等工作名额，避免取消的排队调用仍占在 Tokio 阻塞队列中。
        let worker = self
            .shared
            .workers
            .get_or_init(|| Arc::new(Semaphore::new(super::DEFAULT_WORKERS)))
            .clone()
            .acquire_owned()
            .await
            .expect("worker pool stays open while scopes live");
        let tracking = self.tasks.token();
        Task {
            result: self.shared.worker(call, worker, tracking, None),
            cancel: None,
        }
        .await
    }

    /// 取消只撤回尚未启动的工作；启动后必须交付真实结果，包括迟到的业务失败。
    pub fn spawn_blocking<T: Send + 'static>(
        &self,
        call: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Task<T>, Error> {
        let permit = self.admission()?;
        let cancel = self
            .cancel
            .get_or_init(CancellationToken::new)
            .child_token();
        let stopped = cancel.clone();
        let workers = self
            .shared
            .workers
            .get_or_init(|| Arc::new(Semaphore::new(super::DEFAULT_WORKERS)))
            .clone();
        let tracking = self.tasks.token();
        let result = tokio::spawn(async move {
            let worker = tokio::select! {
                biased;
                () = stopped.cancelled() => return (Err(()), tracking),
                worker = workers.acquire_owned() => worker.expect("worker pool stays open while scopes live"),
            };
            let result = permit
                .0
                .worker(call, worker, tracking, Some(stopped))
                .await
                .expect("started worker is never aborted");
            drop(permit);
            result
        });
        Ok(Task {
            result,
            cancel: Some(cancel),
        })
    }

    pub fn spawn<T, Work>(
        &self,
        call: impl FnOnce(Scope) -> Work + Send + 'static,
    ) -> Result<Task<T>, Error>
    where
        T: Send + 'static,
        Work: Future<Output = T> + Send + 'static,
    {
        let permit = self.admission()?;
        let cancel = self
            .cancel
            .get_or_init(CancellationToken::new)
            .child_token();
        let child = Scope {
            shared: self.shared.clone(),
            cancel: OnceLock::from(cancel.clone()),
            tasks: TaskTracker::new(),
        };
        // 任务体被取消后，child 也可能已析构；这份 tracker 负责等待真实后代退出。
        let tasks = child.tasks.clone();
        let stopped = cancel.clone();
        let tracking = self.tasks.token();
        let result = tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                () = stopped.cancelled() => Err(()),
                result = AssertUnwindSafe(async { call(child).await }).catch_unwind() => {
                    Ok(result.map_err(|fault| permit.0.record(fault)))
                }
            };
            stopped.cancel();
            tasks.close();
            tasks.wait().await;
            drop(permit);
            // 跟踪令牌随返回值移交，未领取结果先析构，令牌最后释放。
            (result, tracking)
        });
        Ok(Task {
            result,
            cancel: Some(cancel),
        })
    }

    /// 交给拥有型处理器的视图仍属于当前边界。
    #[cfg(feature = "job")]
    pub(crate) fn shared(&self) -> Self {
        // 处理器签名接收拥有的 Scope；共享当前边界，不额外派生任务或创建子跟踪器。
        Self {
            shared: self.shared.clone(),
            cancel: OnceLock::from(self.cancel.get_or_init(CancellationToken::new).clone()),
            tasks: self.tasks.clone(),
        }
    }

    /// 捕获失败或取消并发组时，先等本边界的后代退出，再继续业务步骤。
    pub async fn within<T>(&self, call: impl AsyncFnOnce(&Scope) -> T) -> T {
        let cancel = self
            .cancel
            .get_or_init(CancellationToken::new)
            .child_token();
        let boundary = Boundary {
            scope: Scope {
                shared: self.shared.clone(),
                cancel: OnceLock::from(cancel),
                tasks: TaskTracker::new(),
            },
            parent: self,
        };
        let result = AssertUnwindSafe(call(&boundary.scope)).catch_unwind().await;
        boundary.scope.finish().await;
        match result {
            Ok(value) => value,
            Err(fault) => std::panic::resume_unwind(fault),
        }
    }

    pub(super) async fn finish(&self) {
        if let Some(cancel) = self.cancel.get() {
            cancel.cancel();
        }
        self.tasks.close();
        self.tasks.wait().await;
    }

    /// HTTP 升级后协议 future 已结束，但连接内的 WebSocket handler 仍须正常排空。
    #[cfg(feature = "http")]
    pub(crate) async fn drain(&self) {
        self.tasks.close();
        self.tasks.wait().await;
    }

    /// 内部资源任务复用所属 Scope 的故障记录与退出跟踪，不把完成令牌交给资源消费者。
    #[cfg(any(feature = "http", feature = "database", feature = "process"))]
    pub(crate) fn track_resource(&self, work: impl Future<Output = ()> + Send + 'static) {
        track_resource(work, self.tasks.token(), self.shared.clone());
    }

    /// 连接池可持有协议执行器，生命周期仍由创建它的 Scope 管理。
    #[cfg(feature = "http")]
    pub(crate) fn protocol(&self) -> Protocol {
        Protocol {
            cancel: self
                .cancel
                .get_or_init(CancellationToken::new)
                .child_token(),
            tasks: TaskTracker::new(),
            parent: self.tasks.clone(),
            shared: self.shared.clone(),
        }
    }

    /// 清理失败归入口收尾，保留原业务错误；即使业务捕获主错也不能隐藏清理故障。
    pub fn record_cleanup(&self, error: impl std::error::Error + Send + 'static) {
        self.shared.record(Box::new(error));
    }

    pub(super) fn record(&self, fault: Fault) -> Panic {
        self.shared.record(fault)
    }

    pub(super) fn faults(&self) -> Vec<Fault> {
        // wait 已重新传播的故障已经消费，只移除记录，不再作为附加故障报告。
        self.shared
            .faults
            .lock()
            .unwrap()
            .drain(..)
            .filter_map(|fault| fault.take())
            .collect()
    }
}

#[cfg(feature = "http")]
#[derive(Clone)]
pub(crate) struct Protocol {
    pub cancel: CancellationToken,
    tasks: TaskTracker,
    parent: TaskTracker,
    shared: Arc<Shared>,
}

#[cfg(feature = "http")]
impl Protocol {
    pub async fn close(&self) {
        self.cancel.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }
}

#[cfg(feature = "http")]
impl<F: Future<Output = ()> + Send + 'static> hyper::rt::Executor<F> for Protocol {
    fn execute(&self, work: F) {
        if self.cancel.is_cancelled() {
            return;
        }
        let cancel = self.cancel.clone();
        track_resource(
            async move {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => {},
                    () = work => {},
                }
            },
            (self.parent.token(), self.tasks.token()),
            self.shared.clone(),
        );
    }
}

#[cfg(any(feature = "http", feature = "database", feature = "process"))]
fn track_resource(
    work: impl Future<Output = ()> + Send + 'static,
    tracking: impl Send + 'static,
    shared: Arc<Shared>,
) {
    tokio::spawn(async move {
        if let Err(fault) = AssertUnwindSafe(work).catch_unwind().await {
            shared.record(fault);
        }
        drop(tracking);
    });
}

impl Shared {
    fn worker<T: Send + 'static>(
        self: &Arc<Self>,
        call: impl FnOnce() -> T + Send + 'static,
        worker: OwnedSemaphorePermit,
        tracking: TaskTrackerToken,
        cancel: Option<CancellationToken>,
    ) -> tokio::task::JoinHandle<Completion<T>> {
        let shared = self.clone();
        tokio::task::spawn_blocking(move || {
            // 获得名额后仍可能短暂排在 Tokio 队列中，调用真正开始时确认取消状态。
            if cancel.is_some_and(|cancel| cancel.is_cancelled()) {
                return (Err(()), tracking);
            }
            let result = std::panic::catch_unwind(AssertUnwindSafe(call))
                .map_err(|fault| shared.record(fault));
            drop(worker);
            (Ok(result), tracking)
        })
    }

    fn record(&self, fault: Fault) -> Panic {
        let fault = Panic::new(fault);
        self.faults.lock().unwrap().push(fault.clone());
        fault
    }
}

// 只在整个边界的 future 被取消时移交收尾责任；正常路径不派生回收任务。
struct Boundary<'a> {
    scope: Scope,
    parent: &'a Scope,
}

impl Drop for Boundary<'_> {
    fn drop(&mut self) {
        if self.scope.tasks.is_empty() {
            return;
        }
        self.scope.cancel.get().unwrap().cancel();
        self.scope.tasks.close();
        let tasks = self.scope.tasks.clone();
        let tracking = self.parent.tasks.token();
        tokio::spawn(async move {
            tasks.wait().await;
            drop(tracking);
        });
    }
}
