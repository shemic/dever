//! 原表上事务化 ALTER；只接受明确重命名和已声明删除，新增 UUID 由运行时逐行生成。

use super::{
    catalog, constraints,
    schema::{migration, quote},
};
use crate::database::{Column, Error, Parameter, Plan, scalar};
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::Transaction;

pub(super) async fn apply(
    transaction: &Transaction<'_>,
    table: &str,
    relation: u32,
    plan: &Plan,
    pending: usize,
) -> Result<(), Error> {
    let old = catalog::columns(transaction, relation).await?;
    let sources = sources(&old, plan, pending)?;
    let target = constraints::target(plan);
    catalog::drop_indexes(transaction, relation).await?;
    for (column, source) in plan.postgres_columns.iter().zip(&sources) {
        if let Some(source) = source
            && *source != column.name
        {
            transaction
                .batch_execute(&format!(
                    "ALTER TABLE {} RENAME COLUMN {} TO {}",
                    quote(table),
                    quote(source),
                    quote(column.name)
                ))
                .await?;
        }
    }
    constraints::prepare(transaction, table, relation, &target).await?;
    for source in old.keys().filter(|name| {
        !sources
            .iter()
            .flatten()
            .any(|source| *source == name.as_str())
    }) {
        transaction
            .batch_execute(&format!(
                "ALTER TABLE {} DROP COLUMN {}",
                quote(table),
                quote(source)
            ))
            .await?;
    }
    for (column, source) in plan.postgres_columns.iter().zip(&sources) {
        if column.name == "id" {
            continue;
        }
        let prefix = format!(
            "ALTER TABLE {} ALTER COLUMN {}",
            quote(table),
            quote(column.name)
        );
        if let Some(source) = source {
            transaction
                .batch_execute(&format!("{prefix} DROP DEFAULT"))
                .await?;
            if old[*source] != column.kind {
                if let Some(scale) = numeric_scale(column.kind) {
                    let field = quote(column.name);
                    let invalid: bool = transaction.query_one(&format!("SELECT EXISTS(SELECT 1 FROM {} WHERE {field} <> trunc({field},{scale}))", quote(table)), &[]).await?.get(0);
                    if invalid {
                        return Err(migration("Decimal migration would lose fractional digits"));
                    }
                }
                transaction
                    .batch_execute(&format!(
                        "{prefix} TYPE {} USING {}::{}",
                        column.kind,
                        quote(column.name),
                        column.kind
                    ))
                    .await?;
            }
        } else {
            let default = column
                .default
                .map(|value| format!(" DEFAULT ({value})"))
                .unwrap_or_default();
            transaction
                .batch_execute(&format!(
                    "ALTER TABLE {} ADD COLUMN {} {}{default}",
                    quote(table),
                    quote(column.name),
                    column.kind
                ))
                .await?;
            if column.generated {
                backfill_uuid(transaction, table, column).await?;
            }
        }
        if let Some(default) = column.default {
            transaction
                .batch_execute(&format!("{prefix} SET DEFAULT ({default})"))
                .await?;
        }
        transaction
            .batch_execute(&format!(
                "{prefix} {} NOT NULL",
                if column.nullable { "DROP" } else { "SET" }
            ))
            .await?;
    }
    constraints::finish(transaction, table, relation, &target).await?;
    transaction.batch_execute(plan.indexes.postgres).await?;
    Ok(())
}

pub(super) fn sources<'plan>(
    old: &'plan BTreeMap<String, String>,
    plan: &'plan Plan,
    pending: usize,
) -> Result<Vec<Option<&'plan str>>, Error> {
    let mut used = BTreeSet::new();
    let mut sources = Vec::new();
    for column in plan.postgres_columns {
        let previous = plan
            .renames
            .iter()
            .find(|(target, _)| *target == column.name)
            .map(|(_, source)| *source);
        let source = if old.contains_key(column.name) {
            if previous.is_some_and(|previous| old.contains_key(previous)) {
                return Err(migration("both renamed and original columns exist"));
            }
            Some(column.name)
        } else if let Some(previous) = previous {
            if !old.contains_key(previous) {
                return Err(migration("renamed source column does not exist"));
            }
            Some(previous)
        } else {
            None
        };
        if let Some(source) = source {
            if !used.insert(source) {
                return Err(migration(
                    "one old column cannot populate multiple target columns",
                ));
            }
            if !conversion(&old[source], column.kind) {
                return Err(migration(
                    "column storage type change requires an explicit supported conversion",
                ));
            }
        }
        sources.push(source);
    }
    let drops = plan.migrations[pending..]
        .iter()
        .flat_map(|step| step.drops)
        .copied()
        .collect::<BTreeSet<_>>();
    let removed = old
        .keys()
        .map(String::as_str)
        .filter(|name| !used.contains(name))
        .collect::<BTreeSet<_>>();
    if drops != removed {
        return Err(migration(
            "removed columns require matching unapplied drop migrations",
        ));
    }
    Ok(sources)
}

pub(super) fn conversion(old: &str, next: &str) -> bool {
    old == next || (numeric_scale(old).is_some() && numeric_scale(next).is_some())
}

fn numeric_scale(kind: &str) -> Option<u32> {
    let arguments = kind.strip_prefix("numeric(")?.strip_suffix(')')?;
    let (precision, scale) = arguments.split_once(',')?;
    let precision = precision.trim().parse::<u32>().ok()?;
    let scale = scale.trim().parse::<u32>().ok()?;
    (precision > 0 && scale <= precision).then_some(scale)
}

async fn backfill_uuid(
    transaction: &Transaction<'_>,
    table: &str,
    column: &Column,
) -> Result<(), Error> {
    let select = transaction
        .prepare(&format!(
            "SELECT id FROM {} WHERE {} IS NULL AND ($1::bigint IS NULL OR id>$1::bigint) ORDER BY id LIMIT 256",
            quote(table),
            quote(column.name)
        ))
        .await?;
    let update = transaction
        .prepare(&format!(
            "UPDATE {} SET {}=$1::uuid WHERE id=$2::bigint",
            quote(table),
            quote(column.name)
        ))
        .await?;
    let mut previous: Option<i64> = None;
    loop {
        let rows = transaction.query(&select, &[&previous]).await?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            let identifier: i64 = row.get(0);
            let value = Parameter::Uuid(scalar::generated_uuid()?);
            transaction.execute(&update, &[&value, &identifier]).await?;
            previous = Some(identifier);
        }
    }
    Ok(())
}
