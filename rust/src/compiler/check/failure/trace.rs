//! 按真实字段保留错误来源；不同调用重新编号，别名仍指向同一处理义务。

use super::*;

impl State<'_> {
    pub(super) fn unknown(&mut self, kind: &Type, depth: usize) -> Result<ErrorValue, Diagnostic> {
        self.budget(depth)?;
        match kind {
            Type::Named(index) if !self.error_types[*index] => Ok(ErrorValue::default()),
            Type::Named(index) => match &self.definitions[*index].shape {
                Shape::Record(fields) => Ok(ErrorValue::fields(
                    fields
                        .iter()
                        .enumerate()
                        .map(|(index, field)| Ok((index, self.unknown(&field.kind, depth + 1)?)))
                        .collect::<Result<Vec<_>, Diagnostic>>()?,
                )),
                Shape::Choice(variants) => Ok(ErrorValue::variants(
                    (0..variants.len())
                        .map(|variant| {
                            Ok((variant, self.unknown_variant(*index, variant, depth + 1)?))
                        })
                        .collect::<Result<Vec<_>, Diagnostic>>()?,
                )),
            },
            Type::Optional(inner) => Ok(ErrorValue::variants([
                (0, ErrorValue::default()),
                (1, self.unknown(inner, depth + 1)?),
            ])),
            Type::List(inner) | Type::AsyncStream(inner) => Ok(ErrorValue::sequence(
                ErrorSequence::Unknown(Box::new(self.unknown(inner, depth + 1)?)),
            )),
            Type::MapEntry(key, value) => Ok(ErrorValue::fields([
                (0, self.unknown(key, depth + 1)?),
                (1, self.unknown(value, depth + 1)?),
            ])),
            Type::Map(key, value) => {
                let entry = ErrorValue::fields([
                    (0, self.unknown(key, depth + 1)?),
                    (1, self.unknown(value, depth + 1)?),
                ]);
                Ok(ErrorValue::sequence(ErrorSequence::Unknown(Box::new(
                    entry,
                ))))
            }
            _ => Ok(ErrorValue::default()),
        }
    }

    pub(super) fn unknown_variant(
        &mut self,
        definition: usize,
        variant: usize,
        depth: usize,
    ) -> Result<ErrorValue, Diagnostic> {
        self.budget(depth)?;
        let Shape::Choice(variants) = &self.definitions[definition].shape else {
            unreachable!()
        };
        let fields = variants[variant]
            .fields
            .iter()
            .enumerate()
            .map(|(index, field)| Ok((index, self.unknown(&field.kind, depth + 1)?)))
            .collect::<Result<Vec<_>, Diagnostic>>()?;
        Ok(self.variant(definition, variant, ErrorValue::fields(fields)))
    }

    pub(super) fn variant(
        &mut self,
        definition: usize,
        variant: usize,
        mut fields: ErrorValue,
    ) -> ErrorValue {
        let Shape::Choice(variants) = &self.definitions[definition].shape else {
            unreachable!()
        };
        if variants[variant].error {
            fields.tokens.insert(self.token());
            fields.guaranteed = true;
        }
        fields
    }

    pub(super) fn instantiate(
        &mut self,
        template: &ErrorValue,
        mapping: &mut BTreeMap<usize, BTreeSet<usize>>,
        depth: usize,
    ) -> Result<ErrorValue, Diagnostic> {
        self.budget(depth)?;
        let mut value = ErrorValue {
            guaranteed: template.guaranteed,
            ..ErrorValue::default()
        };
        for token in &template.tokens {
            let actual = mapping
                .entry(*token)
                .or_insert_with(|| [self.token()].into());
            self.pending.extend(actual.iter().copied());
            value.tokens.extend(actual.iter().copied());
        }
        for (index, field) in &template.fields {
            value
                .fields
                .insert(*index, self.instantiate(field, mapping, depth + 1)?);
        }
        for (index, variant) in &template.variants {
            value
                .variants
                .insert(*index, self.instantiate(variant, mapping, depth + 1)?);
        }
        value.sequence = match &template.sequence {
            Some(ErrorSequence::Known(values)) => Some(ErrorSequence::Known(
                values
                    .iter()
                    .map(|value| self.instantiate(value, mapping, depth + 1))
                    .collect::<Result<_, _>>()?,
            )),
            Some(ErrorSequence::Unknown(value)) => Some(ErrorSequence::Unknown(Box::new(
                self.instantiate(value, mapping, depth + 1)?,
            ))),
            None => None,
        };
        Ok(value)
    }
}
