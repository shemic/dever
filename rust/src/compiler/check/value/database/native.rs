use super::*;
impl Checker<'_> {
    pub(super) fn model_sql(
        &mut self,
        record: usize,
        index: usize,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        let query = &self.types.definitions[record].model.as_ref().unwrap().sql[index];
        if arguments.len() != query.inputs.len() {
            return Err(Diagnostic::new(
                "C005",
                "SQL argument count differs from its declaration",
                span,
            ));
        }
        let values = arguments
            .iter()
            .zip(&query.inputs)
            .map(|(value, field)| self.field_value(value, field))
            .collect::<Result<Vec<_>, _>>()?;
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
                    relations: Vec::new(),
                    record,
                    error,
                    operation: DatabaseOp::Sql {
                        index,
                        write: !query.readonly,
                    },
                },
                values,
            ),
            query.output.clone(),
            span,
        ))
    }
}
