//! Model 的 DDL、数据迁移、Seed 与历史在同一启动事务中提交。

use super::{Error, Executor, Kind, Sql};
use crate::task::Scope;
use deadpool_sqlite::rusqlite::{Connection, OptionalExtension};
mod group;
mod history;
mod plan;
mod rebuild;
mod verify;
pub use plan::{Column, Migration, Plan, Statement};

impl Executor {
    pub async fn schema(
        &mut self,
        scope: &Scope,
        table: &'static str,
        schema: impl Into<Sql>,
    ) -> Result<(), Error> {
        self.migrate(scope, table, schema, None).await
    }
}

fn apply(
    connection: &Connection,
    table: &str,
    schema: Sql,
    plan: Option<&Plan>,
) -> Result<usize, Error> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS _dever_history (name TEXT PRIMARY KEY, definition TEXT NOT NULL, catalog TEXT NOT NULL);")?;
    let previous: Option<(String, String)> = connection
        .query_row(
            "SELECT definition, catalog FROM _dever_history WHERE name = ?1",
            [table],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    if exists != previous.is_some() {
        return Err(migration("Model catalog differs from recorded history"));
    }
    if let Some((_, recorded)) = &previous
        && *recorded != history::catalog(connection, table)?
    {
        return Err(migration("Model catalog differs from recorded history"));
    }
    let changed = previous
        .as_ref()
        .is_some_and(|(definition, _)| definition != schema.sqlite);
    let pending = plan
        .map(|plan| history::pending(connection, table, plan))
        .transpose()?
        .unwrap_or(0);
    if !exists {
        connection.execute_batch(schema.sqlite)?;
    } else if let Some(plan) = plan {
        for step in &plan.migrations[pending..] {
            history::execute(connection, step.before)?;
        }
        if changed {
            rebuild::apply(connection, table, plan, pending)?;
        } else if plan.migrations[pending..]
            .iter()
            .any(|step| !step.drops.is_empty())
        {
            return Err(migration("drop migration does not match a schema change"));
        }
        for step in &plan.migrations[pending..] {
            history::execute(connection, step.after)?;
        }
    } else if changed {
        return Err(migration(
            "internal schema change requires an explicit upgrade",
        ));
    }
    Ok(pending)
}

fn complete(
    connection: &Connection,
    table: &str,
    schema: Sql,
    plan: Option<&Plan>,
    pending: usize,
) -> Result<(), Error> {
    if let Some(plan) = plan {
        history::seed(connection, table, plan)?;
        history::record(connection, table, plan, pending)?;
    }
    connection.execute("INSERT INTO _dever_history(name, definition, catalog) VALUES (?1,?2,?3) ON CONFLICT(name) DO UPDATE SET definition = excluded.definition, catalog = excluded.catalog",(table,schema.sqlite,history::catalog(connection,table)?))?;
    Ok(())
}

pub(in crate::database) fn validate_migration_prefix(
    records: &[(i64, String, String)],
    plan: &Plan,
) -> Result<usize, Error> {
    for (position, (recorded, name, revision)) in records.iter().enumerate() {
        let Some(expected) = plan.migrations.get(position) else {
            return Err(migration("applied migration was removed"));
        };
        if *recorded != position as i64 || name != expected.name || revision != expected.revision {
            return Err(migration("applied migration content or order changed"));
        }
    }
    Ok(records.len())
}

fn migration(message: &str) -> Error {
    Error::new(Kind::Migration, message)
}
