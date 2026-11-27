//! 静态复合键游标；最后追加 id，翻页不依赖 offset 或 count。
use super::*;
impl Checker<'_> {
    pub(super) fn model_cursor(
        &mut self,
        owner: &str,
        record: usize,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        if arguments.len() > 1 {
            return Err(Diagnostic::new(
                "C005",
                "cursor accepts one query block",
                span,
            ));
        }
        let fields = self.types.definitions[record].columns();
        let mut parameters = Vec::new();
        let mut relations = Vec::new();
        let mut filter = Condition::default();
        let mut order = vec![(0, false)];
        let mut after = Self::node(
            ExpressionKind::Null,
            Type::Optional(Box::new(Type::Named(record))),
            span,
        );
        let mut size = Self::node(
            ExpressionKind::Number(numeric::Number::Int(20)),
            Type::Int,
            span,
        );
        if let Some(block) = arguments.first() {
            for (key, value) in entries(block)? {
                match key {
                    "where" => {
                        filter = self.model_condition(value, record, &mut parameters, true)?
                    }
                    "order" => order = query::model_order(value, fields)?,
                    "with" => relations = self.selected_relations(record, value)?,
                    "after" => after = self.expression(value, Some(&after.value_type))?,
                    "size" => size = self.expression(value, Some(&Type::Int))?,
                    _ => {
                        return Err(Diagnostic::new(
                            "C005",
                            format!("unsupported cursor key {key}"),
                            value.span,
                        ));
                    }
                }
            }
        }
        if let Some(&(index, _)) = order
            .iter()
            .find(|&&(i, _)| matches!(fields[i].kind, Type::Optional(_)))
        {
            return Err(Diagnostic::new(
                "C005",
                "cursor order requires non-null fields",
                fields[index].span,
            ));
        }
        if !order.iter().any(|&(i, _)| i == 0) {
            order.push((0, false));
        }
        let mut terms = Vec::new();
        let mut equal = Vec::new();
        for (position, &(index, ascending)) in order.iter().enumerate() {
            let column = quote(&fields[index].name);
            let parameter = format!("{}{}", '$', parameters.len() + position + 1);
            let comparison = format!("{column} {} {parameter}", if ascending { ">" } else { "<" });
            terms.push(format!(
                "({})",
                equal
                    .iter()
                    .cloned()
                    .chain([comparison])
                    .collect::<Vec<_>>()
                    .join(" AND ")
            ));
            equal.push(format!("{column} = {parameter}"));
        }
        let sorting = order
            .iter()
            .map(|&(i, asc)| {
                format!(
                    "{} {}",
                    quote(&fields[i].name),
                    if asc { "ASC" } else { "DESC" }
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let columns = projection(fields);
        let table = quote(&self.types.definitions[record].table());
        let first = filter.statement(|condition| {
            let where_clause = if condition.is_empty() {
                String::new()
            } else {
                format!(" WHERE {condition}")
            };
            format!(
                "SELECT {columns} FROM {table}{where_clause} ORDER BY {sorting} LIMIT ${}",
                parameters.len() + 1
            )
        });
        // 有无游标在调用处选择 SQL；把标志放进 OR 会使 SQLite 扫描整段索引。
        let matches = terms.join(" OR ");
        let sql = filter.statement(|condition| {
            let filter = if condition.is_empty() { String::new() } else { format!("({condition}) AND ") };
            format!("SELECT {columns} FROM {table} WHERE {filter}({matches}) ORDER BY {sorting} LIMIT ${}", parameters.len() + order.len() + 1)
        });
        let mut values = vec![
            Self::node(first, Type::Text, span),
            Self::node(sql, Type::Text, span),
        ];
        values.extend(parameters);
        values.extend([after, size]);
        let result = self
            .types
            .named(&format!("{owner}.Cursor"), span.source)
            .unwrap();
        let error = self
            .types
            .named("dever.database.Error", span.source)
            .unwrap();
        if propagate {
            self.failures
                .extend((0..10).map(|variant| Failure::Choice(error, variant)));
        }
        Ok(Self::node(
            ExpressionKind::Builtin(
                Builtin::Database {
                    relations,
                    record,
                    error,
                    operation: DatabaseOp::Cursor(order),
                },
                values,
            ),
            Type::Named(result),
            span,
        ))
    }
}
