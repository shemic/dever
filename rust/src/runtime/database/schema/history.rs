//! 先核对真实 catalog 与不可变迁移前缀，失败时不执行业务数据变换。

use super::*;

pub(super) fn catalog(connection: &Connection, table: &str) -> Result<String, Error> {
    let mut statement = connection.prepare("SELECT type, name, sql FROM sqlite_schema WHERE tbl_name = ?1 AND sql IS NOT NULL ORDER BY type, name")?;
    let rows = statement
        .query_map([table], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    serde_json::to_string(&rows).map_err(|_| migration("cannot encode database catalog"))
}

pub(super) fn pending(connection: &Connection, table: &str, plan: &Plan) -> Result<usize, Error> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS _dever_migration (model TEXT NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, revision TEXT NOT NULL, PRIMARY KEY(model,position), UNIQUE(model,name)); CREATE TABLE IF NOT EXISTS _dever_seed (model TEXT PRIMARY KEY, revision TEXT NOT NULL);")?;
    let mut statement = connection.prepare(
        "SELECT position, name, revision FROM _dever_migration WHERE model = ?1 ORDER BY position",
    )?;
    let records = statement
        .query_map([table], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    validate_migration_prefix(&records, plan)
}

pub(super) fn seed(connection: &Connection, table: &str, plan: &Plan) -> Result<(), Error> {
    let previous: Option<String> = connection
        .query_row(
            "SELECT revision FROM _dever_seed WHERE model = ?1",
            [table],
            |row| row.get(0),
        )
        .optional()?;
    if previous.as_deref() == Some(plan.seed_revision) {
        return Ok(());
    }
    execute(connection, plan.seeds)?;
    connection.execute("INSERT INTO _dever_seed(model,revision) VALUES (?1,?2) ON CONFLICT(model) DO UPDATE SET revision = excluded.revision",(table,plan.seed_revision))?;
    Ok(())
}

pub(super) fn record(
    connection: &Connection,
    table: &str,
    plan: &Plan,
    pending: usize,
) -> Result<(), Error> {
    for (position, step) in plan.migrations.iter().enumerate().skip(pending) {
        connection.execute(
            "INSERT INTO _dever_migration(model,position,name,revision) VALUES (?1,?2,?3,?4)",
            (table, position as i64, step.name, step.revision),
        )?;
    }
    Ok(())
}

pub(super) fn execute(connection: &Connection, statements: &[Statement]) -> Result<(), Error> {
    for statement in statements {
        connection.prepare(statement.sql.sqlite)?.execute(
            deadpool_sqlite::rusqlite::params_from_iter((statement.parameters)()?),
        )?;
    }
    Ok(())
}
