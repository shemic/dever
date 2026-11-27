//! 关系只增加明确的 Loaded/Unloaded 字段；数据库仍保存原外键列。
use super::*;
use crate::compiler::model::{Relation, Variant};
use sha2::{Digest, Sha256};

impl Types<'_> {
    pub(in crate::compiler::check::types) fn related_type(
        &mut self,
        kind: Type,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        if let Some(index) = self.related.get(&kind) {
            return Ok(*index);
        }
        let target = match &kind {
            Type::List(inner) | Type::Optional(inner) => inner.as_ref(),
            kind => kind,
        };
        let Type::Named(target) = target else {
            return Err(Diagnostic::new(
                "C005",
                "Related requires a Model record, optional record or list of records",
                span,
            ));
        };
        if !self
            .models
            .values()
            .any(|(_, name)| name == &self.definitions[*target].name)
        {
            return Err(Diagnostic::new(
                "C005",
                "Related requires a Model record",
                span,
            ));
        }
        let label = format!("Related<{}>", self.type_name(&kind));
        let index = self.definitions.len();
        self.definitions.push(Definition {
            related: true,
            model: None,
            name: format!(
                "dever.related.app.Value_{:x}",
                Sha256::digest(label.as_bytes())
            ),
            span: None,
            shape: Shape::Choice(vec![
                Variant {
                    name: "Unloaded".into(),
                    fields: Vec::new(),
                    error: false,
                    display_name: None,
                    label: None,
                },
                Variant {
                    name: "Loaded".into(),
                    fields: vec![Field {
                        model: None,
                        name: "value".into(),
                        kind: kind.clone(),
                        range: None,
                        private: false,
                        span,
                    }],
                    error: false,
                    display_name: None,
                    label: None,
                },
            ]),
        });
        self.error_types.push(false);
        self.related.insert(kind, index);
        Ok(index)
    }

    pub(in crate::compiler::check::types) fn model_relations(
        &mut self,
        declarations: &[ast::Declaration],
    ) -> Vec<Diagnostic> {
        let mut pending = Vec::new();
        let mut errors = Vec::new();
        let records = self
            .definitions
            .iter()
            .enumerate()
            .filter(|(_, d)| d.model.is_some())
            .map(|(i, d)| (d.span.unwrap().source, i))
            .collect::<HashMap<_, _>>();
        for (index, definition) in self.definitions.iter().enumerate() {
            if definition.model.is_none() {
                continue;
            }
            let Shape::Record(fields) = &definition.shape else {
                unreachable!()
            };
            for (key, field) in fields.iter().enumerate().skip(2) {
                if !field.has_local_reference() {
                    continue;
                }
                let kind = match &field.kind {
                    Type::Optional(inner) => inner.as_ref(),
                    kind => kind,
                };
                let Type::ModelId(source) = kind else {
                    continue;
                };
                let Some(name) = field.name.strip_suffix("_id") else {
                    continue;
                };
                if let Some(&target) = records.get(source) {
                    pending.push((
                        index,
                        name.to_owned(),
                        target,
                        key,
                        false,
                        field.private,
                        field.span,
                    ));
                }
            }
        }
        for declaration in declarations {
            let ast::Declaration::Relation { name, target, span } = declaration else {
                continue;
            };
            let checked = (|| {
                names::validate(name, Style::Value, *span)?;
                let Some(&record) = records.get(&span.source) else {
                    return Err(Diagnostic::new(
                        "C003",
                        "relation belongs in a primary Model file",
                        *span,
                    ));
                };
                let path = self.modules[span.source].reference(target);
                let (owner, key_name) = path.rsplit_once('.').ok_or_else(|| {
                    Diagnostic::new("C004", "relation requires a Model foreign key", *span)
                })?;
                let (source, _) = self
                    .models
                    .get(owner)
                    .ok_or_else(|| Diagnostic::new("C004", "unknown relation Model", *span))?;
                let target = records[source];
                let Shape::Record(fields) = &self.definitions[target].shape else {
                    unreachable!()
                };
                let key = fields
                    .iter()
                    .position(|f| f.name == key_name)
                    .ok_or_else(|| {
                        Diagnostic::new("C004", "unknown relation foreign key", *span)
                    })?;
                let field = &fields[key];
                let kind = match &field.kind {
                    Type::Optional(inner) => inner.as_ref(),
                    kind => kind,
                };
                if *kind != Type::ModelId(span.source) || !field.has_local_reference() {
                    return Err(Diagnostic::new(
                        "C005",
                        "relation key must reference this Model",
                        *span,
                    ));
                }
                Ok((
                    record,
                    name.clone(),
                    target,
                    key,
                    true,
                    field.private,
                    *span,
                ))
            })();
            match checked {
                Ok(value) => pending.push(value),
                Err(error) => errors.push(error),
            }
        }
        for (record, name, target, key, many, private, span) in pending {
            let checked = (|| {
                let model = self.definitions[record].model.as_ref().unwrap();
                let other = self.definitions[target].model.as_ref().unwrap();
                if model.database != other.database || model.global != other.global {
                    return Err(Diagnostic::new(
                        "C005",
                        "relations cannot cross physical databases",
                        span,
                    ));
                }
                let Shape::Record(fields) = &self.definitions[record].shape else {
                    unreachable!()
                };
                if fields.iter().any(|f| f.name == name) {
                    return Err(Diagnostic::new(
                        "C001",
                        "relation conflicts with an existing field",
                        span,
                    ));
                }
                let kind = if many {
                    Type::List(Box::new(Type::Named(target)))
                } else if matches!(fields[key].kind, Type::Optional(_)) {
                    Type::Optional(Box::new(Type::Named(target)))
                } else {
                    Type::Named(target)
                };
                let related = self.related_type(kind, span)?;
                let definition = &mut self.definitions[record];
                let Shape::Record(fields) = &mut definition.shape else {
                    unreachable!()
                };
                definition.model.as_mut().unwrap().relations.push(Relation {
                    field: fields.len(),
                    target,
                    key,
                    many,
                });
                fields.push(Field {
                    model: None,
                    name,
                    kind: Type::Named(related),
                    range: None,
                    private,
                    span,
                });
                Ok(())
            })();
            if let Err(error) = checked {
                errors.push(error);
            }
        }
        errors
    }
}
