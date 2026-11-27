//! 有界提交直接复用 FuturesUnordered；空位可用后才调用派生工厂。
use super::{Error, Scope, Selection, Task};
use futures_util::{FutureExt, StreamExt, stream::FuturesUnordered};

pub struct Group<'a, E> {
    scope: &'a Scope,
    tasks: FuturesUnordered<Task<Result<(), E>>>,
    limit: usize,
    closed: bool,
}

impl<'a, E> Group<'a, E> {
    pub fn new(scope: &'a Scope, limit: i64) -> Result<Self, Error> {
        if !(1..=65536).contains(&limit) {
            return Err(Error::InvalidGroupLimit);
        }
        Ok(Self {
            scope,
            tasks: FuturesUnordered::new(),
            limit: limit as usize,
            closed: false,
        })
    }

    pub async fn run(
        &mut self,
        spawn: impl FnOnce() -> Result<Task<Result<(), E>>, Error>,
    ) -> Result<Result<(), E>, Error> {
        if self.closed {
            return Err(Error::GroupClosed);
        }
        // 空组没有完成项；不为它注册唤醒器或访问就绪队列。
        while !self.tasks.is_empty()
            && let Some(Some(result)) = self.tasks.next().now_or_never()
        {
            if !matches!(result, Ok(Ok(()))) {
                return self.failed(result).await;
            }
        }
        if self.tasks.len() == self.limit {
            let result = self.tasks.next().await.expect("full group has members");
            if !matches!(result, Ok(Ok(()))) {
                return self.failed(result).await;
            }
        }
        match spawn() {
            Ok(task) => self.tasks.push(task),
            Err(error) => return self.failed(Err(error)).await,
        }
        Ok(Ok(()))
    }

    async fn failed(
        &mut self,
        result: Result<Result<(), E>, Error>,
    ) -> Result<Result<(), E>, Error> {
        self.closed = true;
        for task in self.tasks.iter() {
            task.cancel();
        }
        let mut cleanup = Selection::new(self.scope);
        for task in std::mem::take(&mut self.tasks) {
            cleanup.join(task).await;
        }
        cleanup.finish(false);
        result
    }

    pub async fn wait(mut self) -> Result<Result<(), E>, Error> {
        if self.closed {
            return Err(Error::GroupClosed);
        }
        while !self.tasks.is_empty()
            && let Some(result) = self.tasks.next().await
        {
            if !matches!(result, Ok(Ok(()))) {
                return self.failed(result).await;
            }
        }
        Ok(Ok(()))
    }

    pub async fn stop(mut self) -> Result<Result<(), E>, Error> {
        for task in self.tasks.iter() {
            task.cancel();
        }
        while !self.tasks.is_empty()
            && let Some(result) = self.tasks.next().await
        {
            if !matches!(result, Ok(Ok(())) | Err(Error::Cancelled)) {
                return self.failed(result).await;
            }
        }
        Ok(Ok(()))
    }
}
