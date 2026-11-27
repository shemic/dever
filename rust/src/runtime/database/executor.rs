//! 一个执行器独占一个租约；未确认完成的 SQL 或事务不会把连接放回池。
use super::{Error, Kind, Parameter, Row, Sql, sqlite};
use crate::task::Scope;
mod stream;
#[cfg(test)]
#[path = "../../../../test/rust/runtime/database/single.rs"]
mod tests;

/// 逐行消费者：业务生成的行解码放在实现里，运行库只通过它接收行，不随调用点复制执行机制。
trait Rows: Send {
    fn row(&mut self, row: &Row<'_>) -> Result<(), Error>;
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any>;
}
impl dyn Rows {
    /// 取回调用方交给 fetch 的同一个消费者；类型由 query 系列函数的泛型参数唯一确定。
    fn finish<R: Rows + 'static>(self: Box<Self>) -> R {
        *self
            .into_any()
            .downcast::<R>()
            .expect("fetch returns the sink it was given")
    }
}
type Fetch<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Box<dyn Rows>, Error>> + Send + 'a>>;
struct One<T, D> {
    value: Option<T>,
    decode: D,
}
impl<T: Send + 'static, D: FnMut(&Row<'_>) -> Result<T, Error> + Send + 'static> Rows
    for One<T, D>
{
    fn row(&mut self, row: &Row<'_>) -> Result<(), Error> {
        self.value = Some((self.decode)(row)?);
        Ok(())
    }
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}
struct Many<T, D> {
    values: Vec<T>,
    decode: D,
}
impl<T: Send + 'static, D: FnMut(&Row<'_>) -> Result<T, Error> + Send + 'static> Rows
    for Many<T, D>
{
    fn row(&mut self, row: &Row<'_>) -> Result<(), Error> {
        self.values.push((self.decode)(row)?);
        Ok(())
    }
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}

pub(super) enum Lease {
    Sqlite(sqlite::Lease),
    #[cfg(feature = "postgres")]
    Postgres(super::postgres::Lease),
}
pub struct Executor {
    pub(super) database: super::Database,
    pub(super) lease: Lease,
    pub(super) transaction: bool,
    failed: bool,
    #[cfg(feature = "stored-bytes")]
    pub(crate) files: crate::upload::Pending,
}
impl Executor {
    #[cfg(feature = "job")]
    pub(crate) fn belongs_to(&self, database: &super::Database) -> bool {
        self.database.same(database)
    }
    pub fn is_postgres(&self) -> bool {
        self.database.is_postgres()
    }
    /// 队列的一次短事务只交接一次阻塞工作；业务已有事务时复用它。
    #[cfg(feature = "job")]
    pub(crate) async fn sqlite_transaction<T: Send + 'static>(
        &mut self,
        scope: &Scope,
        call: impl FnOnce(
            &deadpool_sqlite::rusqlite::Connection,
            &dyn Fn() -> Result<(), Error>,
        ) -> Result<T, Error>
        + Send
        + 'static,
    ) -> Result<T, Error> {
        self.usable()?;
        let nested = self.transaction;
        let lease = match &mut self.lease {
            Lease::Sqlite(lease) => lease,
            #[cfg(feature = "postgres")]
            Lease::Postgres(_) => unreachable!("SQLite operation selected by backend"),
        };
        let result = lease
            .call(scope, move |connection, check| {
                if nested {
                    return call(connection, check);
                }
                let transaction = connection.transaction_with_behavior(
                    deadpool_sqlite::rusqlite::TransactionBehavior::Immediate,
                )?;
                let result = check()
                    .and_then(|()| call(&transaction, check))
                    .and_then(|value| {
                        check()?;
                        Ok(value)
                    });
                match result {
                    Ok(value) => {
                        transaction.commit()?;
                        Ok(value)
                    }
                    Err(error) => match transaction.rollback() {
                        Ok(()) => Err(error),
                        Err(cause) => {
                            Err(Error::new(Kind::Connection, "transaction rollback failed")
                                .caused_by(cause)
                                .with_cause(error))
                        }
                    },
                }
            })
            .await;
        self.failed |= nested && result.is_err();
        result
    }
    /// Worker 已持有业务事务；确认和提交在同一次 SQLite 交接内完成。
    #[cfg(feature = "job")]
    pub(crate) async fn sqlite_finish(
        &mut self,
        scope: &Scope,
        call: impl FnOnce(&deadpool_sqlite::rusqlite::Connection) -> Result<(), Error> + Send + 'static,
    ) -> Result<(), Error> {
        if !self.transaction {
            return Err(Error::new(
                Kind::Database,
                "Job completion requires its business transaction",
            ));
        }
        let ready = self.usable();
        let lease = match &mut self.lease {
            Lease::Sqlite(lease) => lease,
            #[cfg(feature = "postgres")]
            Lease::Postgres(_) => unreachable!("SQLite operation selected by backend"),
        };
        let result = lease
            .call(scope, move |connection, check| {
                let outcome = ready.and_then(|()| call(connection)).and_then(|()| check());
                let finish = connection
                    .execute_batch(if outcome.is_ok() {
                        "COMMIT"
                    } else {
                        "ROLLBACK"
                    })
                    .map_err(Error::from);
                match finish {
                    Ok(()) => Ok(outcome),
                    Err(cause) => Err(match outcome {
                        Ok(()) => cause,
                        Err(error) => error.with_cause(cause),
                    }),
                }
            })
            .await;
        self.transaction = false;
        self.failed = result.is_err();
        result?
    }
    #[cfg(all(feature = "job", feature = "postgres"))]
    pub(crate) async fn postgres_operation<T>(
        &mut self,
        call: impl AsyncFnOnce(&mut deadpool_postgres::Client) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.usable()?;
        let result = match &mut self.lease {
            Lease::Postgres(lease) => lease.call(call).await,
            Lease::Sqlite(_) => unreachable!("PostgreSQL operation selected by backend"),
        };
        self.failed |= self.transaction && result.is_err();
        result
    }
    pub(super) fn in_transaction(&self) -> bool {
        self.transaction
    }
    pub(super) fn new(lease: Lease, database: super::Database) -> Self {
        Self {
            database,
            lease,
            transaction: false,
            failed: false,
            #[cfg(feature = "stored-bytes")]
            files: Default::default(),
        }
    }
    pub async fn execute(
        &mut self,
        scope: &Scope,
        sql: Sql,
        parameters: Vec<Parameter>,
    ) -> Result<u64, Error> {
        self.usable()?;
        let result = match &mut self.lease {
            Lease::Sqlite(lease) => {
                lease
                    .call(scope, move |connection, _| {
                        let mut statement = connection.prepare_cached(sql.sqlite)?;
                        Ok(
                            statement.execute(deadpool_sqlite::rusqlite::params_from_iter(
                                parameters.iter(),
                            ))? as u64,
                        )
                    })
                    .await
            }
            #[cfg(feature = "postgres")]
            Lease::Postgres(lease) => {
                lease
                    .call(async move |client| {
                        let statement = client.prepare_cached(sql.postgres).await?;
                        client
                            .execute_raw(&statement, parameters.iter())
                            .await
                            .map_err(Into::into)
                    })
                    .await
            }
        };
        self.failed |= self.transaction && result.is_err();
        result
    }
    /// 主键、聚合及 LIMIT 1 已由生成 SQL 保证单行，不建立中间结果列表。
    pub async fn query_one<T, D>(
        &mut self,
        scope: &Scope,
        sql: Sql,
        parameters: Vec<Parameter>,
        decode: D,
    ) -> Result<Option<T>, Error>
    where
        T: Send + 'static,
        D: FnMut(&Row<'_>) -> Result<T, Error> + Send + 'static,
    {
        let sink = Box::new(One {
            value: None,
            decode,
        });
        let sink = self.fetch_one(scope, sql, parameters, sink).await?;
        Ok(sink.finish::<One<T, D>>().value)
    }
    pub async fn query<T, D>(
        &mut self,
        scope: &Scope,
        sql: Sql,
        parameters: Vec<Parameter>,
        decode: D,
    ) -> Result<Vec<T>, Error>
    where
        T: Send + 'static,
        D: FnMut(&Row<'_>) -> Result<T, Error> + Send + 'static,
    {
        let sink = Box::new(Many {
            values: Vec::new(),
            decode,
        });
        let sink = self.fetch_all(scope, sql, parameters, sink).await?;
        Ok(sink.finish::<Many<T, D>>().values)
    }
    /// 批量关系的占位符数量随父记录数变化；SQL 所有权随驱动工作交接。
    pub async fn query_owned<T, D>(
        &mut self,
        scope: &Scope,
        sql: Sql<String>,
        parameters: Vec<Parameter>,
        decode: D,
    ) -> Result<Vec<T>, Error>
    where
        T: Send + 'static,
        D: FnMut(&Row<'_>) -> Result<T, Error> + Send + 'static,
    {
        let sink = Box::new(Many {
            values: Vec::new(),
            decode,
        });
        let sink = self.fetch_all_owned(scope, sql, parameters, sink).await?;
        Ok(sink.finish::<Many<T, D>>().values)
    }
    /// 生成代码的每个调用点只带来行解码；租约、期限、取消与线程交接在这里的非泛型函数
    /// 里编译一次。返回装箱 Future，避免下游包为每个调用点重新生成整棵异步状态机。
    fn fetch_one<'a>(
        &'a mut self,
        scope: &'a Scope,
        sql: Sql,
        parameters: Vec<Parameter>,
        mut sink: Box<dyn Rows>,
    ) -> Fetch<'a> {
        Box::pin(async move {
            self.usable()?;
            let result = match &mut self.lease {
                Lease::Sqlite(lease) => {
                    lease
                        .call(scope, move |connection, _| {
                            let mut statement = connection.prepare_cached(sql.sqlite)?;
                            let mut rows = statement.query(
                                deadpool_sqlite::rusqlite::params_from_iter(parameters.iter()),
                            )?;
                            let Some(row) = rows.next()? else {
                                return Ok(sink);
                            };
                            sink.row(&Row::Sqlite(row))?;
                            // RETURNING 可以先交付行再提交；驱动到结束，不能由析构吞掉提交错误。
                            rows.next()?;
                            Ok(sink)
                        })
                        .await
                }
                #[cfg(feature = "postgres")]
                Lease::Postgres(lease) => {
                    lease
                        .call(async move |client| {
                            use futures_util::TryStreamExt;
                            let statement = client.prepare_cached(sql.postgres).await?;
                            let rows = client.query_raw(&statement, parameters.iter()).await?;
                            rows.map_err(Error::from)
                                .try_fold(sink, |mut sink, row| {
                                    let decoded = sink.row(&Row::Postgres(&row));
                                    futures_util::future::ready(decoded.map(|()| sink))
                                })
                                .await
                        })
                        .await
                }
            };
            self.failed |= self.transaction && result.is_err();
            result
        })
    }
    fn fetch_all<'a>(
        &'a mut self,
        scope: &'a Scope,
        sql: Sql,
        parameters: Vec<Parameter>,
        sink: Box<dyn Rows>,
    ) -> Fetch<'a> {
        Box::pin(self.fetch_rows(scope, sql, parameters, sink))
    }
    fn fetch_all_owned<'a>(
        &'a mut self,
        scope: &'a Scope,
        sql: Sql<String>,
        parameters: Vec<Parameter>,
        sink: Box<dyn Rows>,
    ) -> Fetch<'a> {
        Box::pin(self.fetch_rows(scope, sql, parameters, sink))
    }
    async fn fetch_rows(
        &mut self,
        scope: &Scope,
        sql: Sql<impl AsRef<str> + Send + 'static>,
        parameters: Vec<Parameter>,
        mut sink: Box<dyn Rows>,
    ) -> Result<Box<dyn Rows>, Error> {
        self.usable()?;
        let result = match &mut self.lease {
            Lease::Sqlite(lease) => {
                lease
                    .call(scope, move |connection, _| {
                        let mut statement = connection.prepare_cached(sql.sqlite.as_ref())?;
                        let mut rows = statement.query(
                            deadpool_sqlite::rusqlite::params_from_iter(parameters.iter()),
                        )?;
                        while let Some(row) = rows.next()? {
                            sink.row(&Row::Sqlite(row))?;
                        }
                        Ok(sink)
                    })
                    .await
            }
            #[cfg(feature = "postgres")]
            Lease::Postgres(lease) => {
                lease
                    .call(async move |client| {
                        use futures_util::TryStreamExt;
                        let statement = client.prepare_cached(sql.postgres.as_ref()).await?;
                        let rows = client.query_raw(&statement, parameters.iter()).await?;
                        futures_util::pin_mut!(rows);
                        while let Some(row) = rows.try_next().await? {
                            sink.row(&Row::Postgres(&row))?;
                        }
                        Ok(sink)
                    })
                    .await
            }
        };
        self.failed |= self.transaction && result.is_err();
        result
    }
    async fn control(&mut self, scope: &Scope, sql: Sql) -> Result<(), Error> {
        match &mut self.lease {
            Lease::Sqlite(lease) => {
                lease
                    .call(scope, move |connection, _| {
                        connection.execute_batch(sql.sqlite).map_err(Into::into)
                    })
                    .await
            }
            #[cfg(feature = "postgres")]
            Lease::Postgres(lease) => {
                lease
                    .call(async move |client| {
                        client.batch_execute(sql.postgres).await.map_err(Into::into)
                    })
                    .await
            }
        }
    }
    pub async fn begin(&mut self, scope: &Scope) -> Result<bool, Error> {
        self.usable()?;
        if self.transaction {
            return Ok(false);
        }
        self.control(
            scope,
            Sql {
                sqlite: "BEGIN IMMEDIATE",
                postgres: "BEGIN",
            },
        )
        .await?;
        self.transaction = true;
        #[cfg(feature = "postgres")]
        if let Lease::Postgres(lease) = &mut self.lease {
            lease.transaction(true);
        }
        Ok(true)
    }
    pub async fn finish(&mut self, scope: &Scope, owner: bool, success: bool) -> Result<(), Error> {
        self.failed |= !success;
        if !owner {
            return Ok(());
        }
        #[cfg(feature = "stored-bytes")]
        let published = if self.failed {
            Ok(Vec::new())
        } else {
            std::mem::take(&mut self.files).publish(scope).await
        };
        #[cfg(feature = "stored-bytes")]
        {
            self.failed |= published.is_err();
        }
        let rollback = self.failed;
        let result = self
            .control(
                scope,
                Sql::same(if rollback { "ROLLBACK" } else { "COMMIT" }),
            )
            .await;
        self.transaction = false;
        self.failed = result.is_err();
        #[cfg(feature = "stored-bytes")]
        if let (Err(commit), Ok(paths)) = (&result, &published)
            && commit.kind == Kind::Constraint
        {
            for path in paths {
                if let Err(cause) = std::fs::remove_file(path) {
                    scope.record_cleanup(cause);
                }
            }
        }
        result?;
        #[cfg(feature = "postgres")]
        if let Lease::Postgres(lease) = &mut self.lease {
            lease.transaction(false);
        }
        #[cfg(feature = "stored-bytes")]
        published?;
        if rollback && success {
            return Err(Error::new(
                Kind::Database,
                "transaction was marked for rollback",
            ));
        }
        Ok(())
    }
    pub(super) fn usable(&self) -> Result<(), Error> {
        if self.failed {
            Err(Error::new(
                Kind::Database,
                "transaction was marked for rollback",
            ))
        } else {
            Ok(())
        }
    }
}
