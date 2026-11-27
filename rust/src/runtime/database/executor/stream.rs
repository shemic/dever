//! 保留驱动游标，每次最多预读一行；SQLite 复用现有阻塞执行器。
use super::*;

impl Executor {
    pub(in crate::database) async fn produce<T: Send + 'static>(
        &mut self,
        scope: &Scope,
        sql: Sql,
        parameters: Vec<Parameter>,
        mut decode: impl FnMut(&Row<'_>) -> Result<T, Error> + Send + 'static,
        sender: async_channel::Sender<T>,
    ) -> Result<(), Error> {
        self.usable()?;
        let _close = CloseSender(sender.clone());
        match &mut self.lease {
            Lease::Sqlite(lease) => {
                lease
                    .call(scope, move |connection, check| {
                        let mut statement = connection.prepare_cached(sql.sqlite)?;
                        let mut rows = statement.query(
                            deadpool_sqlite::rusqlite::params_from_iter(parameters.iter()),
                        )?;
                        while let Some(row) = rows.next()? {
                            check()?;
                            if sender.send_blocking(decode(&Row::Sqlite(row))?).is_err() {
                                break;
                            }
                        }
                        Ok(())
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
                        futures_util::pin_mut!(rows);
                        while let Some(row) = rows.try_next().await? {
                            let value = decode(&Row::Postgres(&row))?;
                            if sender.send(value).await.is_err() {
                                break;
                            }
                        }
                        Ok(())
                    })
                    .await
            }
        }
    }
}

// 取消/超时会析构异步调用，关闭队列使阻塞中的 SQLite 发送立即退出。
struct CloseSender<T>(async_channel::Sender<T>);
impl<T> Drop for CloseSender<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}
