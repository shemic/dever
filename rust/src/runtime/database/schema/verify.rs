//! 租户选库只核对真实结构与已记录版本，不执行建表或迁移。
use super::*;
use crate::database::executor::Lease;

impl Executor {
    pub async fn verify_schema(
        &mut self,
        scope: &Scope,
        models: &'static [(&'static str, Sql)],
    ) -> Result<(), Error> {
        self.usable()?;
        match &mut self.lease {
            Lease::Sqlite(lease) => {
                lease
                    .call(scope, move |connection, _| {
                        for (table, sql) in models {
                            let previous: Option<(String, String)> = connection
                                .query_row(
                                    "SELECT definition,catalog FROM _dever_history WHERE name=$1",
                                    [table],
                                    |row| Ok((row.get(0)?, row.get(1)?)),
                                )
                                .optional()?;
                            let Some((definition, recorded)) = previous else {
                                return Err(migration("tenant Model schema is missing"));
                            };
                            if definition != sql.sqlite
                                || recorded != history::catalog(connection, table)?
                            {
                                return Err(migration(
                                    "tenant Model schema is outdated or changed",
                                ));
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
                        let transaction =
                            client.build_transaction().read_only(true).start().await?;
                        for (table, sql) in models {
                            let previous = transaction
                                .query_opt(
                                    "SELECT definition,catalog FROM _dever_history WHERE name=$1",
                                    &[table],
                                )
                                .await?;
                            let Some(previous) = previous else {
                                return Err(migration("tenant Model schema is missing"));
                            };
                            let relation =
                                crate::database::postgres::catalog::relation(&transaction, table)
                                    .await?
                                    .ok_or_else(|| migration("tenant Model table is missing"))?;
                            if previous.get::<_, String>(0) != sql.postgres
                                || previous.get::<_, String>(1)
                                    != crate::database::postgres::catalog::fingerprint(
                                        &transaction,
                                        relation,
                                    )
                                    .await?
                            {
                                return Err(migration(
                                    "tenant Model schema is outdated or changed",
                                ));
                            }
                        }
                        transaction.commit().await?;
                        Ok(())
                    })
                    .await
            }
        }
    }
}
