//! 挂起调用直接使用 Tokio；入口拥有运行时，计时器随 future 析构取消。
mod group;
#[doc(hidden)]
pub mod ordered;
mod scope;
mod selection;
pub use group::Group;
pub use selection::Selection;
mod value;

use futures_util::FutureExt;
#[cfg(feature = "http")]
pub(crate) use scope::Protocol;
pub use scope::Scope;
use std::{future::Future, panic::AssertUnwindSafe};
pub use tokio::{join, select, try_join};
pub use value::{Error, Fault, RunError, Task, Timed};

pub const DEFAULT_CAPACITY: usize = 4096;
pub const DEFAULT_WORKERS: usize = 8;

pub fn execute<T>(io: bool, future: impl Future<Output = T>) -> Result<T, std::io::Error> {
    Ok(runtime(io)?.block_on(future))
}

fn runtime(_io: bool) -> Result<tokio::runtime::Runtime, std::io::Error> {
    let mut builder = tokio::runtime::Builder::new_current_thread();
    builder.max_blocking_threads(DEFAULT_WORKERS).enable_time();
    // 驱动由入口效果和实际数据库配置决定，不因可选后端编入就启用。
    #[cfg(any(feature = "net", feature = "process", feature = "job"))]
    if _io {
        builder.enable_io();
    }
    builder.build()
}

/// 只有派生任务的入口使用此边界；业务失败和清理期间发现的故障分别保留。
pub fn run<T, E>(
    io: bool,
    capacity: usize,
    call: impl AsyncFnOnce(&Scope) -> Result<T, E>,
) -> Result<Result<T, RunError<E>>, std::io::Error> {
    if !(1..=65536).contains(&capacity) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "task capacity must be within 1..65536",
        ));
    }
    let scope = Scope::root(capacity);
    Ok(runtime(io)?.block_on(async {
        let result = AssertUnwindSafe(call(&scope)).catch_unwind().await;
        scope.finish().await;
        #[cfg(feature = "worker")]
        scope.close_external().await;
        #[cfg(feature = "process")]
        scope.close_images().await;
        let mut faults = scope.faults();
        match result {
            Ok(Ok(value)) if faults.is_empty() => Ok(value),
            Ok(Ok(_)) => {
                let primary = faults.remove(0);
                Err(RunError::Fault {
                    primary,
                    additional: faults,
                })
            }
            Ok(Err(error)) => Err(RunError::Business {
                error,
                additional: faults,
            }),
            Err(primary) => Err(RunError::Fault {
                primary,
                additional: faults,
            }),
        }
    }))
}

pub async fn sleep(millis: i64) -> Result<(), &'static str> {
    let millis = u64::try_from(millis).map_err(|_| "sleep duration must be nonnegative")?;
    let deadline = tokio::time::Instant::now()
        .checked_add(std::time::Duration::from_millis(millis))
        .ok_or("sleep deadline is out of range")?;
    tokio::time::sleep_until(deadline).await;
    Ok(())
}

/// 长驻服务共用 Tokio 的退出信号；不另起监听进程或调度器。
#[cfg(any(feature = "api", feature = "job"))]
pub(crate) async fn shutdown() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {_=terminate.recv()=>Ok(()),result=tokio::signal::ctrl_c()=>result}
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
