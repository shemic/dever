//! 初始化声明只绑定静态数据和显式删除；执行交给已有迁移器。
use super::*;

impl Types<'_> {
    pub(in crate::compiler::check::types) fn model_initialization(
        &mut self,
        declarations: &[ast::Declaration],
    ) -> Vec<Diagnostic> {
        let mut errors = Vec::new();
        let mut seen = HashSet::new();
        for declaration in declarations {
            if let ast::Declaration::Migration { name, steps, span } = declaration {
                if let Err(error) = self.model_migration(name, steps, *span) {
                    errors.push(error);
                }
                continue;
            }
            let ast::Declaration::Seed { rows, span } = declaration else {
                continue;
            };
            let Some((_, record)) = self.models.get(&self.modules[span.source].identity()) else {
                errors.push(Diagnostic::new(
                    "C005",
                    "seed requires a primary Model in the same file",
                    *span,
                ));
                continue;
            };
            if !seen.insert(span.source) {
                errors.push(Diagnostic::new(
                    "C005",
                    "duplicate Model seed declaration",
                    *span,
                ));
                continue;
            }
            let index = self.names[record];
            match rows
                .iter()
                .map(|row| self.model_seed(index, row))
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(seeds) => self.definitions[index].model.as_mut().unwrap().seeds = seeds,
                Err(error) => errors.push(error),
            }
        }
        errors
    }
    fn model_seed(&self, index: usize, row: &ast::Expression) -> Result<model::Seed, Diagnostic> {
        let invalid = |message| Diagnostic::new("C005", message, row.span);
        let ast::ExpressionKind::Map(entries) = &row.kind else {
            return Err(invalid("seed row requires a direct field block"));
        };
        let definition = &self.definitions[index];
        let Shape::Record(fields) = &definition.shape else {
            unreachable!()
        };
        let mut values = Vec::new();
        for (key, value) in entries {
            let ast::ExpressionKind::Name(name) = &key.kind else {
                return Err(invalid("seed requires static field names"));
            };
            let position = fields
                .iter()
                .position(|f| f.name == *name)
                .ok_or_else(|| invalid("unknown seed field"))?;
            let field = &fields[position];
            if position < 2
                || field.model.as_ref().is_some_and(|m| m.generated)
                || values.iter().any(|(p, _)| *p == position)
            {
                return Err(invalid(
                    "seed cannot override generated fields or duplicate fields",
                ));
            }
            let value = self.model_default(value, &field.kind)?;
            self.validate_model_value(&value, field)?;
            values.push((position, value));
        }
        for (position, field) in fields.iter().enumerate().skip(2) {
            let model = field.model.as_ref().unwrap();
            if !values.iter().any(|(p, _)| *p == position)
                && !model.generated
                && model.default.is_none()
                && !matches!(field.kind, Type::Optional(_))
            {
                return Err(invalid("seed omits a required field"));
            }
        }
        let key = fields
            .iter()
            .enumerate()
            .filter(|(_, f)| f.model.as_ref().is_some_and(|m| m.unique))
            .map(|(index, _)| vec![index])
            .chain(
                definition
                    .model
                    .as_ref()
                    .unwrap()
                    .indexes
                    .iter()
                    .filter(|i| i.unique)
                    .map(|i| i.fields.clone()),
            )
            .find(|key| {
                key.iter().all(|k| {
                    values.iter().any(|(p, value)| {
                        p == k && !matches!(value.kind, model::ExpressionKind::Null)
                    })
                })
            })
            .ok_or_else(|| invalid("seed requires one complete non-null unique key"))?;
        Ok(model::Seed { values, key })
    }
}
