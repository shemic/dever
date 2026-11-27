//! 入口借用同一个数据库上下文；嵌套事务复用外层，物理数据库切换在此拒绝。
use super::{Database, Error, Executor, Kind};
use crate::task::Scope;

#[derive(Default)]
pub struct Context {
    pub(super) current: Option<Executor>,
    pub(super) transaction: bool,
    failed: bool,
    #[cfg(feature = "stored-bytes")]
    files: crate::upload::Pending,
}
impl Context {
    /// 流持有独立租约；关闭接收端解除背压，Scope 负责等待驱动释放。
    pub async fn stream<T: Send + 'static>(
        &mut self,
        scope: &Scope,
        database: &Database,
        sql: super::Sql,
        parameters: Vec<super::Parameter>,
        decode: impl FnMut(&super::Row<'_>) -> Result<T, Error> + Send + 'static,
    ) -> Result<crate::stream::AsyncStream<T, Error>, Error> {
        if self.transaction {
            return Err(Error::new(
                Kind::Database,
                "row streams cannot escape a transaction",
            ));
        }
        self.on(scope, database).await?;
        let mut executor = self.current.take().unwrap();
        let (sender, receiver) = async_channel::bounded(1);
        let task = scope.spawn(move |scope| async move {
            executor
                .produce(&scope, sql, parameters, decode, sender)
                .await
        })?;
        let cancel = task.cancellation().unwrap();
        let (completed, completion) = tokio::sync::oneshot::channel();
        scope.track_resource(async move {
            let result = task.await.map_err(Error::from).and_then(|value| value);
            // 消费者关闭后无需再交付业务结果；Scope 仍等待驱动和阻塞工作退出。
            let _ = completed.send(result);
        });
        Ok(crate::stream::AsyncStream::new(
            futures_util::stream::unfold(
                (receiver, Some(completion), CancelProducer(cancel)),
                |(receiver, mut completion, cancel)| async move {
                    match receiver.recv().await {
                        Ok(value) => Some((Ok(value), (receiver, completion, cancel))),
                        Err(_) => match completion
                            .take()?
                            .await
                            .map_err(|cause| {
                                Error::new(Kind::Database, "database stream producer failed")
                                    .caused_by(cause)
                            })
                            .and_then(|value| value)
                        {
                            Ok(()) => None,
                            Err(error) => Some((Err(error), (receiver, completion, cancel))),
                        },
                    }
                },
            ),
        ))
    }
    /// Job 的业务与确认必须使用 worker 已开启的同一事务和租约。
    #[cfg(feature = "job")]
    pub fn from_executor(executor: Executor) -> Self {
        let transaction = executor.in_transaction();
        Self {
            current: Some(executor),
            transaction,
            failed: false,
            #[cfg(feature = "stored-bytes")]
            files: Default::default(),
        }
    }
    #[cfg(feature = "job")]
    pub fn into_executor(mut self) -> Result<Executor, Error> {
        if self.failed {
            return Err(Error::new(Kind::Database, "Job transaction failed"));
        }
        #[cfg(feature = "stored-bytes")]
        if let Some(executor) = self.current.as_mut() {
            executor.files = self.files;
        }
        self.current.take().ok_or_else(|| {
            Error::new(
                Kind::Database,
                "Job executor was released before confirmation",
            )
        })
    }

    #[cfg(feature = "stored-bytes")]
    pub fn stage_bytes(
        &mut self,
        config: &crate::upload::Config,
        tenant: Option<i64>,
        bytes: crate::Bytes,
    ) -> std::io::Result<crate::value::uuid::Uuid> {
        if !self.transaction {
            return Err(std::io::Error::other("putBytes requires a transaction"));
        }
        self.files.stage(config, tenant, bytes)
    }
    pub fn enter(&mut self) -> bool {
        let owner = !self.transaction;
        self.transaction = true;
        owner
    }
    pub async fn on(&mut self, scope: &Scope, database: &Database) -> Result<&mut Executor, Error> {
        if self.failed {
            return Err(Error::new(Kind::Database, "nested transaction failed"));
        }
        if let Some(executor) = &self.current
            && !executor.database.same(database)
        {
            if executor.in_transaction() {
                self.failed = true;
                return Err(Error::new(
                    Kind::Database,
                    "transaction cannot span physical databases",
                ));
            }
            self.current = None;
        }
        if self.current.is_none() {
            self.current = Some(database.acquire().await?);
        }
        let executor = self.current.as_mut().unwrap();
        if self.transaction {
            executor.begin(scope).await?;
        }
        Ok(executor)
    }
    pub async fn finish(&mut self, scope: &Scope, owner: bool, success: bool) -> Result<(), Error> {
        self.failed |= !success;
        if !owner {
            return Ok(());
        }
        let failed = self.failed;
        #[cfg(feature = "stored-bytes")]
        let files = std::mem::take(&mut self.files);
        let result = match &mut self.current {
            Some(executor) if executor.in_transaction() => {
                #[cfg(feature = "stored-bytes")]
                {
                    executor.files = files;
                }
                executor.finish(scope, true, !failed).await
            }
            #[cfg(feature = "stored-bytes")]
            _ if !failed => files.publish(scope).await.map(drop),
            _ => Ok(()),
        };
        self.current = None;
        self.transaction = false;
        self.failed = false;
        result?;
        if failed && success {
            Err(Error::new(Kind::Database, "nested transaction failed"))
        } else {
            Ok(())
        }
    }
}

struct CancelProducer(tokio_util::sync::CancellationToken);
impl Drop for CancelProducer {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
