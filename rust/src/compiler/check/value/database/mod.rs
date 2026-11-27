//! Model 调用在编译期变成静态 SQL 和具体参数；不生成运行时查询对象。
use super::*;
use crate::compiler::project::Role;
mod cursor;
mod job;
mod native;
mod page;
mod query;
use query::Condition;
mod relation;
mod write;

impl Checker<'_> {
    pub(crate) fn model_returning(&self, value: &mut Expression, record: usize) {
        let ExpressionKind::Builtin(Builtin::Database { operation, .. }, arguments) =
            &mut value.kind
        else {
            unreachable!()
        };
        *operation = DatabaseOp::UpdateOne;
        let ExpressionKind::Text(sql) = &mut arguments[0].kind else {
            unreachable!()
        };
        let fields = self.types.definitions[record].columns();
        sql.push_str(" RETURNING ");
        sql.push_str(&projection(fields));
        value.value_type = Type::Named(record);
    }
    pub(super) fn database(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Option<Expression>, Diagnostic> {
        if matches!(name, "enqueue" | "enqueueAt" | "enqueueMany") {
            return self.enqueue(name, arguments, span, propagate).map(Some);
        }
        if name == "dever.job.states" {
            return self.job_states(arguments, span, propagate).map(Some);
        }
        let Some((owner, method)) = name.rsplit_once('.') else {
            return Ok(None);
        };
        let module = self.types.module(span.source);
        let id = module.reference(&format!("{owner}.id"));
        let identity = id.strip_suffix(".id").unwrap();
        let Some((source, record_name)) = self.types.models.get(identity) else {
            return Ok(None);
        };
        let origin = self.types.module(*source);
        if !matches!(module.role, Role::App | Role::Test)
            || module.component != origin.component
            || module.domain != origin.domain
        {
            return Err(Diagnostic::new(
                "C006",
                "Model operations belong to their owning App",
                span,
            ));
        }
        let record = self.types.named(record_name, span.source).unwrap();
        self.model_operation(identity, record, method, arguments, span, propagate)
            .map(Some)
    }

    // REST 已绑定同领域 Model；共享相同字段校验、SQL 和参数生成。
    pub(crate) fn model_operation(
        &mut self,
        identity: &str,
        record: usize,
        method: &str,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        let fields = self.types.definitions[record].columns();
        let Some(mut operation) = DatabaseOp::builtin(method) else {
            let queries = &self.types.definitions[record].model.as_ref().unwrap().sql;
            let index = queries
                .iter()
                .position(|query| query.name == method)
                .ok_or_else(|| Diagnostic::new("C004", "unknown Model operation", span))?;
            return self.model_sql(record, index, arguments, span, propagate);
        };
        match operation {
            DatabaseOp::Cursor(_) => {
                return self.model_cursor(identity, record, arguments, span, propagate);
            }
            DatabaseOp::List | DatabaseOp::Page { .. } => {
                return self.model_page(identity, record, method, arguments, span, propagate);
            }
            DatabaseOp::CreateMany | DatabaseOp::Upsert(_) => {
                return self.model_write(record, method, arguments, span, propagate);
            }
            _ => {}
        }
        let table = self.types.definitions[record].table();
        let mut values = Vec::new();
        let fail = || Diagnostic::new("C005", "invalid Model operation arguments", span);
        let mut relations = Vec::new();
        let mut result = Type::Named(record);
        let sql = match operation {
            DatabaseOp::NotifyChange | DatabaseOp::WaitChange => {
                let wait = operation == DatabaseOp::WaitChange;
                if arguments.len() != (if wait { 2 } else { 1 }) {
                    return Err(fail());
                }
                values.push(self.expression(&arguments[0], Some(&Type::Text))?);
                if wait {
                    values.push(
                        self.expression(
                            &arguments[1],
                            Some(&Type::Optional(Box::new(Type::Text))),
                        )?,
                    );
                }
                result = if wait { Type::Text } else { Type::Unit };
                ExpressionKind::Text(table.clone())
            }
            DatabaseOp::Create => {
                let [block] = arguments else {
                    return Err(fail());
                };
                let bound =
                    self.model_input(entries(block)?, block.span, record, &mut values, Some(span))?;
                let insert = write::insert(&quote(&table), fields, &bound);
                ExpressionKind::Text(format!("{insert} RETURNING {}", projection(fields)))
            }
            DatabaseOp::Get if matches!(arguments, [id] if !matches!(id.kind, ast::ExpressionKind::Map(_))) =>
            {
                values.push(self.expression(&arguments[0], Some(&fields[0].kind))?);
                let columns = projection(fields);
                ExpressionKind::Text(format!(
                    r#"SELECT {columns} FROM {} WHERE "id" = $1"#,
                    quote(&table)
                ))
            }
            DatabaseOp::Update(_) | DatabaseOp::Delete(_) => {
                let count = if matches!(operation, DatabaseOp::Update(_)) {
                    2
                } else {
                    1
                };
                if arguments.len() != count {
                    return Err(fail());
                }
                let conditional = matches!(arguments[0].kind, ast::ExpressionKind::Map(_));
                let filter = if conditional {
                    self.model_query(arguments.first(), record, &mut values, method)?
                        .filter
                } else {
                    values.push(self.expression(&arguments[0], Some(&fields[0].kind))?);
                    Condition::shared("\"id\" = $1".into())
                };
                if filter.optional {
                    operation = if matches!(operation, DatabaseOp::Update(_)) {
                        DatabaseOp::Update(values.len())
                    } else {
                        DatabaseOp::Delete(values.len())
                    };
                }
                if matches!(operation, DatabaseOp::Update(_)) {
                    let block = &arguments[1];
                    let bound =
                        self.model_input(entries(block)?, block.span, record, &mut values, None)?;
                    let assignments = write::assignments(fields, &bound);
                    let returning = if conditional {
                        result = Type::Int;
                        String::new()
                    } else {
                        operation = DatabaseOp::UpdateOne;
                        format!(" RETURNING {}", projection(fields))
                    };
                    filter.statement(|clause| {
                        format!(
                            "UPDATE {} SET {assignments} WHERE {clause}{returning}",
                            quote(&table)
                        )
                    })
                } else {
                    result = Type::Int;
                    filter
                        .statement(|clause| format!("DELETE FROM {} WHERE {clause}", quote(&table)))
                }
            }
            DatabaseOp::Get
            | DatabaseOp::First
            | DatabaseOp::Count { .. }
            | DatabaseOp::Exists
            | DatabaseOp::Stream => {
                if arguments.len() > 1 || (operation == DatabaseOp::Get && arguments.is_empty()) {
                    return Err(fail());
                }
                let query = self.model_query(arguments.first(), record, &mut values, method)?;
                relations = query.relations;
                let order = query.order.as_deref().unwrap_or(query::DEFAULT_ORDER);
                let all = query.filter.is_empty();
                let filter = query.filter.where_clause();
                match operation {
                    DatabaseOp::Stream => {
                        result = Type::AsyncStream(Box::new(result));
                        let columns = projection(fields);
                        filter.statement(|clause| {
                            format!(
                                "SELECT {columns} FROM {}{clause} ORDER BY {order}",
                                quote(&table)
                            )
                        })
                    }
                    DatabaseOp::Count { .. } => {
                        operation = DatabaseOp::Count { all };
                        result = Type::Int;
                        filter.statement(|clause| {
                            format!("SELECT COUNT(*) FROM {}{clause}", quote(&table))
                        })
                    }
                    DatabaseOp::Exists => {
                        result = Type::Bool;
                        filter.statement(|clause| {
                            format!("SELECT EXISTS(SELECT 1 FROM {}{clause})", quote(&table))
                        })
                    }
                    DatabaseOp::Get | DatabaseOp::First => {
                        if operation == DatabaseOp::First {
                            result = Type::Optional(Box::new(result));
                        }
                        let columns = projection(fields);
                        filter.statement(|clause| {
                            format!(
                                "SELECT {columns} FROM {}{clause} ORDER BY {order} LIMIT 1",
                                quote(&table)
                            )
                        })
                    }
                    _ => unreachable!("read operation"),
                }
            }
            DatabaseOp::Sql { .. }
            | DatabaseOp::UpdateOne
            | DatabaseOp::List
            | DatabaseOp::Page { .. }
            | DatabaseOp::PageItems
            | DatabaseOp::Cursor(_)
            | DatabaseOp::CreateMany
            | DatabaseOp::Upsert(_) => unreachable!(),
        };
        let error = self
            .types
            .named("dever.database.Error", span.source)
            .unwrap();
        if propagate {
            self.failures
                .extend((0..10).map(|v| Failure::Choice(error, v)));
        }
        values.insert(0, Self::node(sql, Type::Text, span));
        Ok(Self::node(
            ExpressionKind::Builtin(
                Builtin::Database {
                    relations,
                    record,
                    error,
                    operation,
                },
                values,
            ),
            result,
            span,
        ))
    }

    fn model_input<'a>(
        &mut self,
        entries: impl IntoIterator<Item = (&'a str, &'a ast::Expression)>,
        span: Span,
        record: usize,
        values: &mut Vec<Expression>,
        created_at: Option<Span>,
    ) -> Result<Vec<(usize, usize)>, Diagnostic> {
        let fields = self.types.definitions[record].columns();
        let mut bound = Vec::new();
        let mut seen = BTreeSet::new();
        for (name, value) in entries {
            let Some((index, field)) = fields.iter().enumerate().find(|(_, f)| f.name == name)
            else {
                return Err(Diagnostic::new(
                    "C005",
                    format!("unknown Model field {name}"),
                    value.span,
                ));
            };
            if index < 2 || field.model.as_ref().is_some_and(|m| m.generated) {
                return Err(Diagnostic::new(
                    "C005",
                    "cannot write a generated Model field",
                    value.span,
                ));
            }
            if !seen.insert(index) {
                return Err(Diagnostic::new(
                    "C005",
                    "duplicate Model block key",
                    value.span,
                ));
            }

            let value = self.expression(value, Some(&field.kind))?;
            values.push(Self::node(
                ExpressionKind::Builtin(
                    Builtin::ModelInput {
                        write: true,
                        record,
                        field: index,
                    },
                    vec![value],
                ),
                field.kind.clone(),
                span,
            ));
            bound.push((index, values.len()));
        }
        if let Some(created_at) = created_at {
            for (index, field) in fields.iter().enumerate().skip(2) {
                if seen.contains(&index) {
                    continue;
                }
                let kind = if field.model.as_ref().is_some_and(|m| m.generated) {
                    ExpressionKind::Builtin(Builtin::ModelUuid, vec![])
                } else if let Some(default) = field.model.as_ref().and_then(|m| m.default.as_ref())
                {
                    ExpressionKind::Builtin(
                        Builtin::ModelInput {
                            write: true,
                            record,
                            field: index,
                        },
                        vec![default.clone()],
                    )
                } else if matches!(field.kind, Type::Optional(_)) {
                    ExpressionKind::Null
                } else {
                    return Err(Diagnostic::new(
                        "C005",
                        format!("missing Model field {}", field.name),
                        span,
                    ));
                };
                values.push(Self::node(kind, field.kind.clone(), span));
                bound.push((index, values.len()));
            }
            values.push(Self::node(
                ExpressionKind::Builtin(Builtin::ModelNow, vec![]),
                Type::DateTime,
                created_at,
            ));
            bound.push((1, values.len())); // created_at 是第二个内置列。
        } else if bound.is_empty() {
            return Err(Diagnostic::new(
                "C005",
                "update requires at least one field",
                span,
            ));
        }
        Ok(bound)
    }
}

fn entries(block: &ast::Expression) -> Result<Vec<(&str, &ast::Expression)>, Diagnostic> {
    let ast::ExpressionKind::Map(entries) = &block.kind else {
        return Err(Diagnostic::new(
            "C005",
            "expected a Model field or query block",
            block.span,
        ));
    };
    let mut names = BTreeSet::new();
    entries
        .iter()
        .map(|(key, value)| {
            let name = match &key.kind {
                ast::ExpressionKind::Name(name)
                | ast::ExpressionKind::Literal(ast::Literal::Text(name)) => name.as_str(),
                _ => {
                    return Err(Diagnostic::new(
                        "C005",
                        "Model keys must be field names",
                        key.span,
                    ));
                }
            };
            if !names.insert(name) {
                return Err(Diagnostic::new(
                    "C005",
                    "duplicate Model block key",
                    key.span,
                ));
            }
            Ok((name, value))
        })
        .collect()
}
fn quote(name: &str) -> String {
    format!("\"{name}\"")
}
