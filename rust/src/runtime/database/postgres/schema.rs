//! Model 的结构、数据变换、Seed 和历史共同提交；失败后确认回滚才归还连接。

use super::{alter, catalog, history};
use crate::database::{Error, Kind, Plan, Sql};
use tokio_postgres::{Client, Transaction};

pub(in crate::database) async fn migrate(
    client: &mut Client,
    targets: &[(&str, Sql, Option<&Plan>)],
) -> Result<(), Error> {
    let transaction = client.transaction().await?;
    let outcome = async {
        transaction
            .query_one(
                "SELECT pg_advisory_xact_lock(1145390661, hashtext(current_schema()))",
                &[],
            )
            .await?;
        history::initialize(&transaction).await?;
        let mut pending = Vec::with_capacity(targets.len());
        for (table, schema, plan) in targets {
            pending.push(apply(&transaction, table, schema.postgres, *plan).await?);
        }
        // 所有表结构先就绪，seed 才能引用本组新建的其他表。
        for ((table, schema, plan), pending) in targets.iter().zip(pending) {
            complete(&transaction, table, schema.postgres, *plan, pending).await?;
        }
        Ok::<_, Error>(())
    }
    .await;
    match outcome {
        Ok(()) => transaction.commit().await.map_err(|error| {
            Error::new(Kind::Connection, "schema commit failed").with_cause(error.into())
        }),
        Err(error) => match transaction.rollback().await {
            Ok(()) => Err(error),
            Err(rollback) => Err(Error::new(Kind::Connection, "schema rollback failed")
                .with_cause(error.with_cause(rollback.into()))),
        },
    }
}

async fn apply(
    transaction: &Transaction<'_>,
    table: &str,
    schema: &str,
    plan: Option<&Plan>,
) -> Result<usize, Error> {
    let previous = transaction
        .query_opt(
            "SELECT definition, catalog FROM _dever_history WHERE name = $1",
            &[&table],
        )
        .await?;
    let relation = catalog::relation(transaction, table).await?;
    if relation.is_some() != previous.is_some() {
        return Err(migration("Model catalog differs from recorded history"));
    }
    if let Some(relation) = relation {
        transaction
            .batch_execute(&format!(
                "LOCK TABLE {} IN ACCESS EXCLUSIVE MODE",
                quote(table)
            ))
            .await?;
        if previous.as_ref().unwrap().get::<_, String>(1)
            != catalog::fingerprint(transaction, relation).await?
        {
            return Err(migration("Model catalog differs from recorded history"));
        }
    }
    let changed = previous
        .as_ref()
        .is_some_and(|row| row.get::<_, String>(0) != schema);
    let pending = if let Some(plan) = plan {
        history::pending(transaction, table, plan).await?
    } else {
        0
    };
    match (relation, plan) {
        (None, _) => {
            if pending != 0 || history::seed_revision(transaction, table).await?.is_some() {
                return Err(migration("Model catalog differs from recorded history"));
            }
            transaction.batch_execute(schema).await?;
        }
        (Some(relation), Some(plan)) => {
            for step in &plan.migrations[pending..] {
                history::execute(transaction, step.before).await?;
            }
            if changed {
                alter::apply(transaction, table, relation, plan, pending).await?;
            } else if plan.migrations[pending..]
                .iter()
                .any(|step| !step.drops.is_empty())
            {
                return Err(migration("drop migration does not match a schema change"));
            }
            for step in &plan.migrations[pending..] {
                history::execute(transaction, step.after).await?;
            }
        }
        (Some(_), None) if changed => {
            return Err(migration(
                "internal schema change requires an explicit upgrade",
            ));
        }
        _ => (),
    }
    if let Some(plan) = plan {
        let names: Vec<_> = plan.postgres_columns.iter().map(|c| c.name).collect();
        let comments: Vec<_> = plan.postgres_columns.iter().map(|c| c.comment).collect();
        let rows = transaction.query("SELECT format('COMMENT ON COLUMN %I.%I.%I IS %L',current_schema(),$1::text,a.attname,w.comment) FROM unnest($2::text[],$3::text[]) AS w(name,comment) JOIN pg_attribute a ON a.attrelid=to_regclass(format('%I.%I',current_schema(),$1::text)) AND a.attname=w.name AND NOT a.attisdropped WHERE col_description(a.attrelid,a.attnum) IS DISTINCT FROM w.comment", &[&table,&names,&comments]).await?;
        for row in rows {
            transaction.batch_execute(row.get(0)).await?;
        }
    }
    Ok(pending)
}

async fn complete(
    transaction: &Transaction<'_>,
    table: &str,
    schema: &str,
    plan: Option<&Plan>,
    pending: usize,
) -> Result<(), Error> {
    if let Some(plan) = plan {
        history::seed(transaction, table, plan).await?;
        history::record(transaction, table, plan, pending).await?;
    }
    let relation = catalog::relation(transaction, table)
        .await?
        .ok_or_else(|| migration("compiled Model table was not created"))?;
    let fingerprint = catalog::fingerprint(transaction, relation).await?;
    transaction.execute("INSERT INTO _dever_history(name,definition,catalog) VALUES ($1,$2,$3) ON CONFLICT(name) DO UPDATE SET definition=excluded.definition,catalog=excluded.catalog", &[&table, &schema, &fingerprint]).await?;
    Ok(())
}

pub(super) fn migration(message: &str) -> Error {
    Error::new(Kind::Migration, message)
}

pub(super) fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
