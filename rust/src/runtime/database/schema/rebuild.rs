//! 用目标表约束验证全部旧数据，再原子替换；失败保留原表、记录和序列号。

use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn apply(
    connection: &Connection,
    table: &str,
    plan: &Plan,
    pending: usize,
) -> Result<(), Error> {
    let temporary = format!("_dever_build_{table}");
    let prefix = format!("CREATE TABLE {}", quote(table));
    connection.execute_batch(&plan.create.sqlite.replacen(
        &prefix,
        &format!("CREATE TABLE {}", quote(&temporary)),
        1,
    ))?;
    let old = columns(connection, table)?;
    let next = columns(connection, &temporary)?;
    let mut used = BTreeSet::new();
    let mut fields = Vec::new();
    let mut values = Vec::new();
    for (name, kind) in &next {
        let previous = plan
            .renames
            .iter()
            .find(|(target, _)| target == name)
            .map(|(_, old)| *old);
        let source = if old.contains_key(name) {
            if previous.is_some_and(|previous| old.contains_key(previous)) {
                return Err(migration("both renamed and original columns exist"));
            }
            Some(name.as_str())
        } else if let Some(previous) = previous {
            if !old.contains_key(previous) {
                return Err(migration("renamed source column does not exist"));
            }
            Some(previous)
        } else {
            None
        };
        let Some(source) = source else {
            continue;
        };
        if !used.insert(source.to_owned()) {
            return Err(migration(
                "one old column cannot populate multiple target columns",
            ));
        }
        let old_kind = &old[source];
        let value = if old_kind == kind {
            quote(source)
        } else if let (Some((old_precision, old_scale)), Some((precision, scale))) =
            (decimal(old_kind), decimal(kind))
        {
            format!(
                "_dever_decimal({}, {old_precision}, {old_scale}, {precision}, {scale})",
                quote(source)
            )
        } else {
            return Err(migration(
                "column storage type change requires an explicit supported conversion",
            ));
        };
        fields.push(quote(name));
        values.push(value);
    }
    let drops = plan.migrations[pending..]
        .iter()
        .flat_map(|step| step.drops)
        .copied()
        .collect::<BTreeSet<_>>();
    let removed = old
        .keys()
        .filter(|name| !used.contains(*name))
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if removed != drops {
        return Err(migration(
            "removed columns require matching unapplied drop migrations",
        ));
    }
    let sequence = sequence(connection, table)?;
    connection.execute(
        &format!(
            "INSERT INTO {} ({}) SELECT {} FROM {}",
            quote(&temporary),
            fields.join(","),
            values.join(","),
            quote(table)
        ),
        [],
    )?;
    connection.execute_batch(&format!(
        "DROP TABLE {}; ALTER TABLE {} RENAME TO {}; {}",
        quote(table),
        quote(&temporary),
        quote(table),
        plan.indexes.sqlite
    ))?;
    if let Some(sequence) = sequence {
        connection.execute(
            "UPDATE sqlite_sequence SET seq = MAX(seq, ?2) WHERE name = ?1",
            (table, sequence),
        )?;
    }
    Ok(())
}

fn columns(connection: &Connection, table: &str) -> Result<BTreeMap<String, String>, Error> {
    let mut statement =
        connection.prepare("SELECT name, type FROM pragma_table_xinfo(?1) ORDER BY cid")?;
    Ok(statement
        .query_map([table], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?)
}

fn sequence(connection: &Connection, table: &str) -> Result<Option<i64>, Error> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'sqlite_sequence')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(None);
    }
    Ok(connection
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = ?1",
            [table],
            |row| row.get(0),
        )
        .optional()?)
}

fn decimal(kind: &str) -> Option<(u32, u32)> {
    let arguments = kind.strip_prefix("TEXT(")?.strip_suffix(')')?;
    let (precision, scale) = arguments.split_once(',')?;
    Some((precision.trim().parse().ok()?, scale.trim().parse().ok()?))
}

fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
