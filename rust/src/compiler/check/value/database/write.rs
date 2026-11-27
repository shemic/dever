//! 批量写入复用字段合同；生成一条参数化 SQL，由数据库承担原子性和唯一性。
use super::*;
impl Checker<'_> {
    pub(super) fn model_write(
        &mut self,
        record: usize,
        method: &str,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        let fields = self.types.definitions[record].columns();
        let table = quote(&self.types.definitions[record].table());
        let mut parameters = Vec::new();
        let invalid = |message| Diagnostic::new("C005", message, span);
        let (sql, operation, output) = if method == "createMany" {
            let [list] = arguments else {
                return Err(invalid(
                    "createMany requires one direct list of field blocks",
                ));
            };
            let ast::ExpressionKind::List(rows) = &list.kind else {
                return Err(invalid(
                    "createMany requires one direct list of field blocks",
                ));
            };
            let mut tuples = Vec::with_capacity(rows.len());
            let mut slots = vec![String::new(); fields.len() - 1];
            for row in rows {
                let bound =
                    self.model_input(entries(row)?, row.span, record, &mut parameters, Some(span))?;
                // 表达式按源码顺序求值，SQL 的每一行按表列顺序绑定。
                for (column, parameter) in bound {
                    slots[column - 1] = format!("${parameter}");
                }
                tuples.push(format!("({})", slots.join(",")));
            }
            let sql = if tuples.is_empty() {
                String::new()
            } else {
                let columns = fields[1..]
                    .iter()
                    .map(|f| quote(&f.name))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "INSERT INTO {table} ({columns}) VALUES {}",
                    tuples.join(",")
                )
            };
            (sql, DatabaseOp::CreateMany, Type::Int)
        } else {
            let [key, create, update] = arguments else {
                return Err(invalid(
                    "upsert requires unique key, create and update field blocks",
                ));
            };
            let keys = entries(key)?;
            let positions = keys
                .iter()
                .map(|(name, _)| fields.iter().position(|f| f.name == *name))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| invalid("unknown upsert key"))?;
            let model = self.types.definitions[record].model.as_ref().unwrap();
            let unique = positions.len() == 1
                && fields[positions[0]]
                    .model
                    .as_ref()
                    .is_some_and(|m| m.unique)
                || model.indexes.iter().any(|index| {
                    index.unique
                        && index.fields.len() == positions.len()
                        && index.fields.iter().all(|f| positions.contains(f))
                });
            if !unique {
                return Err(invalid("upsert key must match a complete unique index"));
            }
            if keys.iter().any(|(_, value)| {
                matches!(value.kind, ast::ExpressionKind::Literal(ast::Literal::Null))
            }) {
                return Err(invalid("upsert key cannot be null"));
            }
            let create_fields = entries(create)?;
            let bound = self.model_input(
                keys.iter().copied().chain(create_fields),
                create.span,
                record,
                &mut parameters,
                Some(span),
            )?;
            let insert = insert(&table, fields, &bound);
            let updates = entries(update)?;
            let assignments = if updates.is_empty() {
                // 空更新仍返回已存在记录，由同一条语句完成冲突处理。
                let key = quote(keys[0].0);
                format!("{key}=excluded.{key}")
            } else {
                let bound =
                    self.model_input(updates, update.span, record, &mut parameters, None)?;
                assignments(fields, &bound)
            };
            let returning = projection(fields);
            let sql = format!(
                "{insert} ON CONFLICT ({}) DO UPDATE SET {assignments} RETURNING {returning}",
                keys.iter()
                    .map(|(name, _)| quote(name))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            (sql, DatabaseOp::Upsert(keys.len()), Type::Named(record))
        };
        let error = self
            .types
            .named("dever.database.Error", span.source)
            .unwrap();
        if propagate {
            self.failures
                .extend((0..10).map(|variant| Failure::Choice(error, variant)));
        }
        parameters.insert(0, Self::node(ExpressionKind::Text(sql), Type::Text, span));
        Ok(Self::node(
            ExpressionKind::Builtin(
                Builtin::Database {
                    relations: Vec::new(),
                    record,
                    error,
                    operation,
                },
                parameters,
            ),
            output,
            span,
        ))
    }
}

pub(super) fn insert(table: &str, fields: &[Field], bound: &[(usize, usize)]) -> String {
    let columns = bound
        .iter()
        .map(|&(i, _)| quote(&fields[i].name))
        .collect::<Vec<_>>()
        .join(",");
    let parameters = bound
        .iter()
        .map(|&(_, n)| format!("${n}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("INSERT INTO {table} ({columns}) VALUES ({parameters})")
}

pub(super) fn assignments(fields: &[Field], bound: &[(usize, usize)]) -> String {
    bound
        .iter()
        .map(|&(i, n)| format!(r#""{}"=${n}"#, fields[i].name))
        .collect::<Vec<_>>()
        .join(",")
}
