//! 约束直接来自编译器；保留主键和仍被外键引用的唯一键，CHECK/FK 由 PostgreSQL 验证。

use super::schema::{migration, quote};
use crate::database::{Error, Plan};
use tokio_postgres::Transaction;

pub(super) struct Constraint {
    name: String,
    kind: String,
    definition: String,
    columns: Vec<String>,
}

pub(super) fn target(plan: &Plan) -> Vec<Constraint> {
    plan.postgres_columns
        .iter()
        .flat_map(|column| {
            column
                .constraints
                .iter()
                .map(|(name, kind, definition)| Constraint {
                    name: (*name).into(),
                    kind: (*kind).into(),
                    definition: (*definition).into(),
                    columns: vec![column.name.into()],
                })
        })
        .collect()
}

async fn read(transaction: &Transaction<'_>, relation: u32) -> Result<Vec<Constraint>, Error> {
    Ok(transaction.query("SELECT conname::text,contype::text,ARRAY(SELECT a.attname::text FROM unnest(c.conkey) WITH ORDINALITY AS field(number,position) JOIN pg_attribute a ON a.attrelid=c.conrelid AND a.attnum=field.number ORDER BY field.position) FROM pg_constraint c WHERE conrelid=$1 AND contype IN ('p','u','c','f','x') ORDER BY conname", &[&relation]).await?
        .iter().map(|row| Constraint { name: row.get(0), kind: row.get(1), columns: row.get(2), definition: String::new() }).collect())
}

fn same_key(left: &Constraint, right: &Constraint) -> bool {
    matches!(left.kind.as_str(), "p" | "u")
        && left.kind == right.kind
        && left.columns == right.columns
}

pub(super) async fn prepare(
    transaction: &Transaction<'_>,
    table: &str,
    relation: u32,
    target: &[Constraint],
) -> Result<(), Error> {
    let current = read(transaction, relation).await?;
    let mut renames = Vec::new();
    for (position, constraint) in current.iter().enumerate() {
        let matching = target.iter().find(|next| same_key(constraint, next));
        if constraint.kind == "p" {
            if matching.is_none() {
                return Err(migration("Model primary key cannot change"));
            }
            continue;
        }
        if !constraint.name.starts_with("_dever_") {
            return Err(migration("Model contains an unmanaged constraint"));
        }
        if let Some(next) = matching {
            if constraint.name != next.name {
                let temporary = format!("_dever_moving_{position}");
                transaction
                    .batch_execute(&format!(
                        "ALTER TABLE {} RENAME CONSTRAINT {} TO {}",
                        quote(table),
                        quote(&constraint.name),
                        quote(&temporary)
                    ))
                    .await?;
                renames.push((temporary, &next.name));
            }
        } else {
            transaction
                .batch_execute(&format!(
                    "ALTER TABLE {} DROP CONSTRAINT {}",
                    quote(table),
                    quote(&constraint.name)
                ))
                .await?;
        }
    }
    for (temporary, name) in renames {
        transaction
            .batch_execute(&format!(
                "ALTER TABLE {} RENAME CONSTRAINT {} TO {}",
                quote(table),
                quote(&temporary),
                quote(name)
            ))
            .await?;
    }
    Ok(())
}

pub(super) async fn finish(
    transaction: &Transaction<'_>,
    table: &str,
    relation: u32,
    target: &[Constraint],
) -> Result<(), Error> {
    let current = read(transaction, relation).await?;
    for constraint in target {
        if !current.iter().any(|old| same_key(old, constraint)) {
            transaction
                .batch_execute(&format!(
                    "ALTER TABLE {} ADD CONSTRAINT {} {}",
                    quote(table),
                    quote(&constraint.name),
                    constraint.definition
                ))
                .await?;
        }
    }
    Ok(())
}
