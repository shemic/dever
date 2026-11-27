//! 条件结构只在编译期展开，用户值全部参数化；写入不能省略 where。
use super::*;
#[derive(Default)]
pub(super) struct Condition {
    pub(super) optional: bool,
    postgres: String,
    sqlite: Option<String>,
}

impl Condition {
    pub(super) fn shared(postgres: String) -> Self {
        Self {
            postgres,
            sqlite: None,
            optional: false,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.postgres.is_empty()
    }

    pub(super) fn where_clause(self) -> Self {
        if self.is_empty() {
            self
        } else {
            self.map(|sql| format!(" WHERE {sql}"))
        }
    }

    fn map(self, render: impl Fn(&str) -> String) -> Self {
        Self {
            optional: self.optional,
            postgres: render(&self.postgres),
            sqlite: self.sqlite.as_deref().map(render),
        }
    }

    fn join(self, operator: &str, other: Self) -> Self {
        let render = |left: &str, right: &str| format!("({left} {operator} {right})");
        let sqlite = (self.sqlite.is_some() || other.sqlite.is_some()).then(|| {
            render(
                self.sqlite.as_deref().unwrap_or(&self.postgres),
                other.sqlite.as_deref().unwrap_or(&other.postgres),
            )
        });
        Self {
            optional: self.optional && other.optional,
            postgres: render(&self.postgres, &other.postgres),
            sqlite,
        }
    }

    pub(super) fn statement(&self, render: impl Fn(&str) -> String) -> ExpressionKind {
        let postgres = render(&self.postgres);
        match &self.sqlite {
            Some(sqlite) => ExpressionKind::QuerySql {
                sqlite: render(sqlite),
                postgres,
            },
            None => ExpressionKind::Text(postgres),
        }
    }
}

#[derive(Default)]
pub(super) struct Query {
    pub filter: Condition,
    pub order: Option<String>,
    pub relations: Vec<usize>,
    pub page: Option<Expression>,
    pub size: Option<Expression>,
}

pub(super) const DEFAULT_ORDER: &str = "\"id\" DESC";

impl Checker<'_> {
    pub(super) fn model_query(
        &mut self,
        block: Option<&ast::Expression>,
        record: usize,
        values: &mut Vec<Expression>,
        method: &str,
    ) -> Result<Query, Diagnostic> {
        let mut query = Query::default();
        let Some(block) = block else {
            return Ok(query);
        };
        let fields = self.types.definitions[record].columns();
        for (key, value) in entries(block)? {
            match key {
                "where" => query.filter = self.model_condition(value, record, values, true)?,
                "with" if matches!(method, "get" | "first" | "list" | "page") => {
                    query.relations = self.selected_relations(record, value)?
                }
                "page" if method == "page" => {
                    query.page = Some(self.expression(value, Some(&Type::Int))?)
                }
                "size" if method == "page" => {
                    query.size = Some(self.expression(value, Some(&Type::Int))?)
                }
                "limit" if method == "list" => {
                    query.size = Some(self.expression(value, Some(&Type::Int))?)
                }
                "order" if matches!(method, "get" | "first" | "stream" | "list" | "page") => {
                    query.order = Some(
                        model_order(value, fields)?
                            .iter()
                            .map(|&(index, ascending)| {
                                format!(
                                    "{} {}",
                                    quote(&fields[index].name),
                                    if ascending { "ASC" } else { "DESC" }
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                }
                _ => {
                    return Err(Diagnostic::new(
                        "C005",
                        format!("unsupported query key {key}"),
                        value.span,
                    ));
                }
            }
        }
        if matches!(method, "get" | "update" | "delete") && query.filter.is_empty() {
            return Err(Diagnostic::new(
                "C005",
                "conditional operation requires where",
                block.span,
            ));
        }
        Ok(query)
    }
    pub(super) fn model_condition(
        &mut self,
        value: &ast::Expression,
        record: usize,
        values: &mut Vec<Expression>,
        absent_matches: bool,
    ) -> Result<Condition, Diagnostic> {
        let fields = self.types.definitions[record].columns();
        if let ast::ExpressionKind::Unary(op, inner) = &value.kind
            && op == "not"
        {
            let condition = self.model_condition(inner, record, values, !absent_matches)?;
            return Ok(condition.map(|sql| format!("(NOT ({sql}))")));
        }
        if let ast::ExpressionKind::Call(target, arguments) = &value.kind {
            return self.model_condition_call(
                value,
                target,
                arguments,
                record,
                values,
                absent_matches,
            );
        }
        let ast::ExpressionKind::Binary(op, left, right) = &value.kind else {
            return Err(Diagnostic::new(
                "C005",
                "where requires a Model condition",
                value.span,
            ));
        };
        if matches!(op.as_str(), "and" | "or") {
            let and = op == "and";
            let start = values.len() + 1;
            let left = self.model_condition(left, record, values, and)?;
            let right = self.model_condition(right, record, values, and)?;
            let mut group = left.join(if and { "AND" } else { "OR" }, right);
            // 整组被省略时，取外层运算的单位值。非空参数的比较保留 SQL 的空值语义。
            if group.optional && and != absent_matches {
                let missing = (start..=values.len())
                    .map(|p| format!("${p} IS NULL"))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                group = group.map(|sql| {
                    if absent_matches {
                        format!("({sql} OR ({missing}))")
                    } else {
                        format!("({sql} AND NOT ({missing}))")
                    }
                });
            }
            return Ok(group);
        }
        let (index, field) = condition_field(left, fields)?;
        let column = quote(&field.name);
        let token = comparison_token(op, field, value.span)?;
        if matches!(right.kind, ast::ExpressionKind::Literal(ast::Literal::Null)) {
            if !matches!(field.kind, Type::Optional(_)) || !matches!(op.as_str(), "==" | "!=") {
                return Err(Diagnostic::new(
                    "C005",
                    "null comparison requires an optional field",
                    value.span,
                ));
            }
            return Ok(Condition::shared(format!(
                "{column} IS {}NULL",
                if op == "!=" { "NOT " } else { "" }
            )));
        }
        let parameter = self.condition_parameter(
            right,
            record,
            index,
            field,
            values,
            matches!(op.as_str(), "==" | "!="),
        )?;
        Ok(Condition::shared(format!("{column} {token} ${parameter}")))
    }

    fn model_condition_call(
        &mut self,
        source: &ast::Expression,
        target: &ast::Expression,
        arguments: &[ast::Expression],
        record: usize,
        values: &mut Vec<Expression>,
        absent_matches: bool,
    ) -> Result<Condition, Diagnostic> {
        let fields = self.types.definitions[record].columns();
        match (&target.kind, arguments) {
            (ast::ExpressionKind::Name(op), [comparison]) if op == "ifSet" => {
                let (column, operand, operator) = match &comparison.kind {
                    ast::ExpressionKind::Binary(op, field, value) => {
                        (field.as_ref(), value.as_ref(), op.as_str())
                    }
                    ast::ExpressionKind::Call(target, args)
                        if let ast::ExpressionKind::Field(field, method) = &target.kind
                            && method == "contains"
                            && let [value] = args.as_slice() =>
                    {
                        (field.as_ref(), value, "contains")
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            "C005",
                            "ifSet requires a comparison or contains",
                            comparison.span,
                        ));
                    }
                };
                let (index, field) = condition_field(column, fields)?;
                if operator == "contains" && field.kind != Type::Text {
                    return Err(Diagnostic::new(
                        "C005",
                        "contains requires a non-null Model Text field",
                        column.span,
                    ));
                }
                let column = quote(&field.name);
                let token = if operator == "contains" {
                    operator
                } else {
                    comparison_token(operator, field, comparison.span)?
                };
                let mut field = field.clone();
                if !matches!(field.kind, Type::Optional(_)) {
                    field.kind = Type::Optional(Box::new(field.kind));
                }
                let p = self.condition_parameter(
                    operand,
                    record,
                    index,
                    &field,
                    values,
                    matches!(operator, "==" | "!="),
                )?;
                let test = if operator == "contains" {
                    format!("strpos({column},${p}) > 0")
                } else {
                    format!("{column} {token} ${p}")
                };
                let sql = if absent_matches {
                    format!("({test} OR ${p} IS NULL)")
                } else {
                    format!("({test} AND ${p} IS NOT NULL)")
                };
                Ok(Condition {
                    optional: true,
                    ..Condition::shared(sql)
                })
            }
            (ast::ExpressionKind::Name(op), [field, list]) if op == "in" => {
                let (index, field) = condition_field(field, fields)?;
                let ast::ExpressionKind::List(items) = &list.kind else {
                    let cast = match field.kind {
                        Type::Int | Type::ModelId(_) => "::bigint",
                        Type::Text => "",
                        _ => {
                            return Err(Diagnostic::new(
                                "C005",
                                "runtime in requires a non-null Int, model ID or Text field",
                                list.span,
                            ));
                        }
                    };
                    let kind = Type::List(Box::new(field.kind.clone()));
                    let input = self.expression(list, Some(&kind))?;
                    values.push(Self::node(
                        ExpressionKind::Builtin(
                            Builtin::ModelInput {
                                record,
                                field: index,
                                write: false,
                            },
                            vec![input],
                        ),
                        kind,
                        list.span,
                    ));
                    let p = values.len();
                    let column = quote(&field.name);
                    return Ok(Condition {
                        optional: false,
                        postgres: format!(
                            "{column} IN (SELECT v{cast} FROM jsonb_array_elements_text(${p}::text::jsonb) AS selected(v))"
                        ),
                        sqlite: Some(format!("{column} IN (SELECT value FROM json_each(${p}))")),
                    });
                };
                if !(1..=100).contains(&items.len()) {
                    return Err(Diagnostic::new(
                        "C005",
                        "in requires between 1 and 100 values",
                        list.span,
                    ));
                }
                let names = items
                    .iter()
                    .map(|item| {
                        self.condition_parameter(item, record, index, field, values, true)
                            .map(|p| format!("${p}"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Condition::shared(format!(
                    "{} IN ({})",
                    quote(&field.name),
                    names.join(",")
                )))
            }
            (ast::ExpressionKind::Name(op), [column, low, high]) if op == "between" => {
                let (index, field) = condition_field(column, fields)?;
                let low = self.condition_parameter(low, record, index, field, values, false)?;
                let high = self.condition_parameter(high, record, index, field, values, false)?;
                Ok(Condition::shared(format!(
                    "{} BETWEEN ${low} AND ${high}",
                    quote(&field.name)
                )))
            }
            (ast::ExpressionKind::Name(op), [column, needle])
                if matches!(op.as_str(), "startsWith" | "endsWith") =>
            {
                let (_, field) = condition_field(column, fields)?;
                if field.kind != Type::Text
                    && !matches!(&field.kind, Type::Optional(inner) if **inner == Type::Text)
                {
                    return Err(Diagnostic::new(
                        "C005",
                        "text condition requires a Model Text field",
                        column.span,
                    ));
                }
                values.push(self.expression(needle, Some(&Type::Text))?);
                let parameter = values.len();
                let column = quote(&field.name);
                let needle = format!("${parameter}");
                let sqlite_column = format!("CAST({column} AS BLOB)");
                let sqlite_needle = format!("CAST({needle} AS BLOB)");
                let (postgres, sqlite) = if op == "startsWith" {
                    (
                        format!("starts_with({column},{needle})"),
                        format!("instr({sqlite_column},{sqlite_needle}) = 1"),
                    )
                } else {
                    // SQLite 的 Text length 在 NUL 处停止；按字节比较仍保留完整 UTF-8。
                    (
                        format!("right({column},length({needle})) = {needle}"),
                        format!(
                            "substr({sqlite_column},length({sqlite_column})-length({sqlite_needle})+1) = {sqlite_needle}"
                        ),
                    )
                };
                Ok(Condition {
                    postgres,
                    sqlite: Some(sqlite),
                    optional: false,
                })
            }
            (ast::ExpressionKind::Field(column, method), [needle]) if method == "contains" => {
                let (_, field) = condition_field(column, fields)?;
                if field.kind != Type::Text {
                    return Err(Diagnostic::new(
                        "C005",
                        "contains requires a non-null Model Text field",
                        column.span,
                    ));
                }
                values.push(self.expression(needle, Some(&Type::Text))?);
                Ok(Condition::shared(format!(
                    "strpos({},${}) > 0",
                    quote(&field.name),
                    values.len()
                )))
            }
            _ => Err(Diagnostic::new(
                "C005",
                "invalid Model condition function or arguments",
                source.span,
            )),
        }
    }

    fn condition_parameter(
        &mut self,
        source: &ast::Expression,
        record: usize,
        index: usize,
        field: &Field,
        values: &mut Vec<Expression>,
        equality: bool,
    ) -> Result<usize, Diagnostic> {
        let expression = self.expression(source, Some(&field.kind))?;
        let normalize = equality && field.text_normalization().is_some_and(|mode| {
            !matches!(expression.kind, ExpressionKind::Variable(i) if self.locals[i].input_contract().is_some_and(|input| input.text == mode))
        });
        let expression = if normalize || field.model.as_ref().is_some_and(|m| m.decimal.is_some()) {
            Self::node(
                ExpressionKind::Builtin(
                    Builtin::ModelInput {
                        record,
                        field: index,
                        write: false,
                    },
                    vec![expression],
                ),
                field.kind.clone(),
                source.span,
            )
        } else {
            expression
        };
        values.push(expression);
        Ok(values.len())
    }
}

fn comparison_token(op: &str, field: &Field, span: Span) -> Result<&'static str, Diagnostic> {
    Ok(match op {
        "==" if matches!(field.kind, Type::Optional(_)) => "IS NOT DISTINCT FROM",
        "!=" if matches!(field.kind, Type::Optional(_)) => "IS DISTINCT FROM",
        "==" => "=",
        "!=" => "<>",
        "<" => "<",
        "<=" => "<=",
        ">" => ">",
        ">=" => ">=",
        _ => {
            return Err(Diagnostic::new(
                "C005",
                "unsupported Model comparison",
                span,
            ));
        }
    })
}

fn condition_field<'a>(
    source: &ast::Expression,
    fields: &'a [Field],
) -> Result<(usize, &'a Field), Diagnostic> {
    let ast::ExpressionKind::Name(name) = &source.kind else {
        return Err(Diagnostic::new(
            "C005",
            "comparison must start with a Model field",
            source.span,
        ));
    };
    fields
        .iter()
        .enumerate()
        .find(|(_, field)| &field.name == name)
        .ok_or_else(|| {
            Diagnostic::new(
                "C005",
                "comparison must start with a Model field",
                source.span,
            )
        })
}

// 保留排序字段身份，游标检查和 SQL 生成共用，不反解析 SQL 文本。
pub(super) fn model_order(
    value: &ast::Expression,
    fields: &[Field],
) -> Result<Vec<(usize, bool)>, Diagnostic> {
    let items = match &value.kind {
        ast::ExpressionKind::List(items) => items.as_slice(),
        _ => std::slice::from_ref(value),
    };
    if items.is_empty() {
        return Err(Diagnostic::new("C005", "order cannot be empty", value.span));
    }
    let mut keys = Vec::new();
    for item in items {
        let ast::ExpressionKind::Field(base, direction) = &item.kind else {
            return Err(Diagnostic::new(
                "C005",
                "order requires field.asc or field.desc",
                item.span,
            ));
        };
        let name = base.path().unwrap_or_default();
        let Some(index) = fields.iter().position(|field| field.name == name) else {
            return Err(Diagnostic::new(
                "C005",
                "invalid Model order field",
                item.span,
            ));
        };
        if !matches!(direction.as_str(), "asc" | "desc") || keys.iter().any(|&(i, _)| i == index) {
            return Err(Diagnostic::new(
                "C005",
                "invalid or duplicate Model order field",
                item.span,
            ));
        }
        keys.push((index, direction == "asc"));
    }
    Ok(keys)
}
