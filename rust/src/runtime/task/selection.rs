//! 输家收尾不抢占已观察到的主错误；未交付故障仍由入口日志负责。
use super::{Scope, Task, value::Panic};
use std::{
    future::{Future, poll_fn},
    pin::Pin,
    task::{Poll, ready},
};

pub struct Selection<'a> {
    scope: &'a Scope,
    fault: Option<Panic>,
}

impl<'a> Selection<'a> {
    pub fn new(scope: &'a Scope) -> Self {
        Self { scope, fault: None }
    }

    /// 调用方已向全部输家请求取消；这里只领取结果，避免重复取消。
    pub fn join<'b, T: 'b>(&'b mut self, mut task: Task<T>) -> impl Future<Output = ()> + 'b {
        poll_fn(move |context| {
            let result = ready!(Pin::new(&mut task.result).poll(context));
            let fault = match result {
                Ok((Ok(Err(fault)), _)) => Some(fault),
                Err(error) if !error.is_cancelled() => Some(self.scope.record(error.into_panic())),
                _ => None,
            };
            if self.fault.is_none() {
                self.fault = fault;
            }
            Poll::Ready(())
        })
    }

    pub fn finish(self, successful: bool) {
        if successful && let Some(fault) = self.fault {
            std::panic::resume_unwind(fault.take().expect("unclaimed selection fault"));
        }
    }
}
