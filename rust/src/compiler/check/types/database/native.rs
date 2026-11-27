//! 具名 SQL 在 Model 声明；只有已证明的自有表查询能建立只读保证。
use super::*;
use crate::compiler::model::ModelSql;
mod proof;

impl Types<'_> {
    pub(in crate::compiler::check::types) fn model_sql(
        &mut self,
        declarations: &[ast::Declaration],
    ) -> Vec<Diagnostic> {
        declarations
            .iter()
            .filter_map(|declaration| {
                let ast::Declaration::Sql {
                    name,
                    inputs,
                    outputs,
                    value,
                    span,
                } = declaration
                else {
                    return None;
                };
                self.native_sql(name, inputs, outputs, value, *span).err()
            })
            .collect()
    }

    fn native_sql(
        &mut self,
        name: &str,
        inputs: &[ast::Field],
        outputs: &[ast::Field],
        value: &ast::Expression,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let invalid = |message| Diagnostic::new("C014", message, span);
        names::validate(name, Style::Function, span)?;
        let module = &self.modules[span.source];
        let (_, record) = self
            .models
            .get(&module.identity())
            .ok_or_else(|| invalid("SQL requires a primary Model in the same file"))?;
        let model_index = self.names[record];
        if model::DatabaseOp::builtin(name).is_some()
            || self.definitions[model_index]
                .model
                .as_ref()
                .unwrap()
                .sql
                .iter()
                .any(|q| q.name == name)
        {
            return Err(invalid("duplicate or reserved Model SQL operation"));
        }
        let [output] = outputs else {
            return Err(invalid("SQL requires one record output"));
        };
        for field in inputs.iter().chain(outputs) {
            if field.private || !field.modifiers.is_empty() || field.kind.handler.is_some() {
                return Err(invalid(
                    "SQL signatures cannot declare private fields, handlers or storage modifiers",
                ));
            }
        }
        if !output.kind.bounds.is_empty() || !output.kind.parameters.is_empty() {
            return Err(invalid(
                "SQL output shape cannot declare scalar constraints",
            ));
        }
        let inputs = self.fields(inputs)?;
        for field in &inputs {
            self.model_storage(&field.kind, field.span)?;
        }
        let output = self.reference(&output.kind)?;
        let row = match &output {
            Type::Optional(inner) | Type::List(inner) => inner.as_ref(),
            kind => kind,
        };
        let Type::Named(record) = row else {
            return Err(invalid(
                "SQL output requires a record, optional record or List of records",
            ));
        };
        let definition = &self.definitions[*record];
        let Shape::Record(fields) = &definition.shape else {
            return Err(invalid("SQL output requires a record"));
        };
        let origin = definition
            .span
            .ok_or_else(|| invalid("SQL output requires a source record"))?;
        if origin.source != span.source
            && !(self.modules[origin.source].role == Role::App
                && module.same_domain(&self.modules[origin.source]))
        {
            return Err(invalid("SQL result must belong to this Model or its App"));
        }
        if *record != model_index && fields.iter().any(|f| f.private || f.range.is_some()) {
            return Err(invalid(
                "SQL result records require public unconstrained scalar fields",
            ));
        }
        for field in fields {
            self.model_storage(&field.kind, field.span)?;
        }
        let ast::ExpressionKind::Map(entries) = &value.kind else {
            return Err(invalid("SQL requires sqlite and postgres text fields"));
        };
        let mut sqlite = None;
        let mut postgres = None;
        for (key, value) in entries {
            let (
                ast::ExpressionKind::Name(name),
                ast::ExpressionKind::Literal(ast::Literal::Text(text)),
            ) = (&key.kind, &value.kind)
            else {
                return Err(invalid("SQL dialects require literal text"));
            };
            let target = match name.as_str() {
                "sqlite" => &mut sqlite,
                "postgres" => &mut postgres,
                _ => return Err(invalid("unknown SQL dialect field")),
            };
            if target.replace(text.clone()).is_some() {
                return Err(invalid("duplicate SQL dialect field"));
            }
        }
        let (Some(sqlite), Some(postgres)) = (sqlite, postgres) else {
            return Err(invalid("SQL requires both sqlite and postgres"));
        };
        let mut dependencies = Vec::new();
        let mut readonly = true;
        for (text, postgres) in [(&sqlite, false), (&postgres, true)] {
            let statement = sql::parse(text, postgres, inputs.len(), span)?;
            readonly &= proof::query(
                &statement,
                model_index,
                &self.definitions,
                &mut dependencies,
                span,
            )?;
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        let query = ModelSql {
            name: name.into(),
            span,
            inputs,
            record: *record,
            output,
            sqlite,
            postgres,
            readonly,
            dependencies,
        };
        self.definitions[model_index]
            .model
            .as_mut()
            .unwrap()
            .sql
            .push(query);
        Ok(())
    }
}
