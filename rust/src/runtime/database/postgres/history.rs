//! 历史前缀不可改写；新表跳过旧数据变换，但仍执行当前 Seed 并记录全部迁移。

use crate::database::schema::validate_migration_prefix;
use crate::database::{Error, Plan, Statement};
use tokio_postgres::Transaction;

pub(super) async fn initialize(transaction: &Transaction<'_>) -> Result<(), Error> {
    transaction
        .batch_execute(include_str!("initialize.sql"))
        .await?;
    Ok(())
}

pub(super) async fn pending(
    transaction: &Transaction<'_>,
    table: &str,
    plan: &Plan,
) -> Result<usize, Error> {
    let rows = transaction
        .query(
            "SELECT position,name,revision FROM _dever_migration WHERE model=$1 ORDER BY position",
            &[&table],
        )
        .await?;
    let records = rows
        .iter()
        .map(|row| (row.get(0), row.get(1), row.get(2)))
        .collect::<Vec<_>>();
    validate_migration_prefix(&records, plan)
}

pub(super) async fn seed_revision(
    transaction: &Transaction<'_>,
    table: &str,
) -> Result<Option<String>, Error> {
    Ok(transaction
        .query_opt("SELECT revision FROM _dever_seed WHERE model=$1", &[&table])
        .await?
        .map(|row| row.get(0)))
}

pub(super) async fn seed(
    transaction: &Transaction<'_>,
    table: &str,
    plan: &Plan,
) -> Result<(), Error> {
    if seed_revision(transaction, table).await?.as_deref() == Some(plan.seed_revision) {
        return Ok(());
    }
    execute(transaction, plan.seeds).await?;
    transaction.execute("INSERT INTO _dever_seed(model,revision) VALUES ($1,$2) ON CONFLICT(model) DO UPDATE SET revision=excluded.revision", &[&table, &plan.seed_revision]).await?;
    Ok(())
}

pub(super) async fn record(
    transaction: &Transaction<'_>,
    table: &str,
    plan: &Plan,
    pending: usize,
) -> Result<(), Error> {
    for (position, step) in plan.migrations.iter().enumerate().skip(pending) {
        transaction
            .execute(
                "INSERT INTO _dever_migration(model,position,name,revision) VALUES ($1,$2,$3,$4)",
                &[&table, &(position as i64), &step.name, &step.revision],
            )
            .await?;
    }
    Ok(())
}

pub(super) async fn execute(
    transaction: &Transaction<'_>,
    statements: &[Statement],
) -> Result<(), Error> {
    for statement in statements {
        let prepared = transaction.prepare(statement.sql.postgres).await?;
        let values = (statement.parameters)()?;
        transaction.execute_raw(&prepared, values.iter()).await?;
    }
    Ok(())
}
