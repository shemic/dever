//! 一个 SQLite 物理库一起更新结构与 seed；外键检查通过后才提交。
use super::{Error, Executor, Kind, Plan, Sql, apply, complete, migration};
use crate::{database::executor::Lease, task::Scope};
use deadpool_sqlite::rusqlite::{Connection, TransactionBehavior};

type Target = (&'static str, Sql, Option<&'static Plan>);

impl Executor {
    pub async fn migrate(
        &mut self,
        scope: &Scope,
        table: &'static str,
        schema: impl Into<Sql>,
        plan: Option<&'static Plan>,
    ) -> Result<(), Error> {
        self.migrate_group(scope, vec![(table, schema.into(), plan)])
            .await
    }
    pub async fn migrate_group(
        &mut self,
        scope: &Scope,
        targets: Vec<Target>,
    ) -> Result<(), Error> {
        self.usable()?;
        if self.transaction {
            return Err(migration(
                "schema initialization cannot run inside an application transaction",
            ));
        }
        match &mut self.lease {
            Lease::Sqlite(lease) => {
                lease
                    .call(scope, move |connection, check| {
                        let rebuild = targets.iter().any(|(_, _, plan)| plan.is_some());
                        // SQLite 重建父表不能触发子表级联删除；成功或失败都恢复连接上的外键开关。
                        if rebuild {
                            connection.execute_batch("PRAGMA foreign_keys=OFF")?;
                        }
                        let result = transact(connection, &targets, rebuild, check);
                        if rebuild
                            && let Err(restore) = connection.execute_batch("PRAGMA foreign_keys=ON")
                        {
                            let restore =
                                Error::new(Kind::Connection, "foreign key restoration failed")
                                    .caused_by(restore);
                            return Err(match result {
                                Ok(()) => restore,
                                Err(error) => restore.with_cause(error),
                            });
                        }
                        result
                    })
                    .await
            }
            #[cfg(feature = "postgres")]
            Lease::Postgres(lease) => {
                lease
                    .call(async move |client| {
                        crate::database::postgres::schema::migrate(client, &targets).await
                    })
                    .await
            }
        }
    }
}
fn transact(
    connection: &mut Connection,
    targets: &[Target],
    check_foreign_keys: bool,
    check: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = (|| {
        check()?;
        let pending = targets
            .iter()
            .map(|(table, schema, plan)| apply(&transaction, table, *schema, *plan))
            .collect::<Result<Vec<_>, _>>()?;
        for ((table, schema, plan), pending) in targets.iter().zip(pending) {
            complete(&transaction, table, *schema, *plan, pending)?;
        }
        if check_foreign_keys
            && transaction
                .prepare("PRAGMA foreign_key_check")?
                .query([])?
                .next()?
                .is_some()
        {
            return Err(migration("schema migration violates a foreign key"));
        }
        check()
    })();
    match result {
        Ok(()) => transaction.commit().map_err(Into::into),
        Err(error) => match transaction.rollback() {
            Ok(()) => Err(error),
            Err(rollback) => Err(Error::new(Kind::Connection, "schema rollback failed")
                .caused_by(rollback)
                .with_cause(error)),
        },
    }
}
