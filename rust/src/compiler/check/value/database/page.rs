//! 分页保留 count 和具体 Page，分页值仍是类型化 Int 参数。
use super::*;
impl Checker<'_> {
    pub(super) fn model_page(
        &mut self,
        owner: &str,
        record: usize,
        method: &str,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        let paged = method == "page";
        if arguments.len() > 1 {
            return Err(Diagnostic::new("C005", "invalid data read arguments", span));
        }
        let fields = self.types.definitions[record].columns();
        let mut parameters = Vec::new();
        let query = self.model_query(arguments.first(), record, &mut parameters, method)?;
        let order = query.order.as_deref().unwrap_or(query::DEFAULT_ORDER);
        let all = query.filter.is_empty();
        let filter = query.filter.where_clause();
        let table = self.types.definitions[record].table();
        let columns = projection(fields);
        let table = quote(&table);
        let offset = if paged {
            format!(" OFFSET ${}", parameters.len() + 2)
        } else {
            String::new()
        };
        let sql = filter.statement(|clause| {
            format!(
                "SELECT {columns} FROM {table}{clause} ORDER BY {order} LIMIT ${}{offset}",
                parameters.len() + 1
            )
        });
        let mut values = vec![Self::node(sql, Type::Text, span)];
        if paged {
            let count = filter.statement(|clause| format!("SELECT COUNT(*) FROM {table}{clause}"));
            values.push(Self::node(count, Type::Text, span));
        }
        values.extend(parameters);
        let integer = |value| {
            Self::node(
                ExpressionKind::Number(numeric::Number::Int(value)),
                Type::Int,
                span,
            )
        };
        if paged {
            values.push(query.page.unwrap_or_else(|| integer(1)));
        }
        values.push(query.size.unwrap_or_else(|| integer(20)));
        let (operation, result) = if paged {
            let page = self
                .types
                .named(&format!("{owner}.Page"), span.source)
                .unwrap();
            (DatabaseOp::Page { all }, Type::Named(page))
        } else {
            (DatabaseOp::List, Type::List(Box::new(Type::Named(record))))
        };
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
                    relations: query.relations,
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
}
