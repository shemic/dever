//! 类型图同样禁止递归；容器不成为绕过类型和键约束的路径。

use super::Types;
use crate::compiler::model::*;
use crate::syntax::{diagnostic::Diagnostic, source::Span};

pub(super) fn has_errors(shape: &Shape, errors: &[bool]) -> bool {
    if matches!(shape, Shape::Choice(variants) if variants.iter().any(|variant| variant.error)) {
        return true;
    }
    let mut pending = fields(shape)
        .into_iter()
        .map(|field| &field.kind)
        .collect::<Vec<_>>();
    while let Some(kind) = pending.pop() {
        match kind {
            Type::Named(index) if errors[*index] => return true,
            Type::List(inner)
            | Type::Optional(inner)
            | Type::Channel(inner)
            | Type::AsyncStream(inner)
            | Type::Stream(inner) => pending.push(inner),
            Type::Map(key, value) | Type::MapEntry(key, value) => {
                pending.extend([key.as_ref(), value.as_ref()])
            }
            _ => {}
        }
    }
    false
}

fn fields(shape: &Shape) -> Vec<&Field> {
    match shape {
        Shape::Record(fields) => fields.iter().collect(),
        Shape::Choice(variants) => variants
            .iter()
            .flat_map(|variant| &variant.fields)
            .collect(),
    }
}

impl Types<'_> {
    pub fn validate(&self, kind: &Type, span: Span) -> Result<(), Diagnostic> {
        let mut pending = vec![kind];
        while let Some(current) = pending.pop() {
            if *current == Type::Upload && *kind != Type::Upload {
                return Err(Diagnostic::new(
                    "C014",
                    "Upload cannot be nested in a container",
                    span,
                ));
            }
            let kind = current;
            if matches!(
                kind,
                Type::Null | Type::Unit | Type::Never | Type::Task(_) | Type::Group(_)
            ) {
                return Err(Diagnostic::new(
                    "C005",
                    "collection requires a concrete element type; declare its type",
                    span,
                ));
            }
            validate_map(kind, &self.definitions, span)?;
            if matches!(kind, Type::Channel(_) | Type::AsyncStream(_))
                && !transferable(kind, &self.definitions, |_| &[])
            {
                return Err(Diagnostic::new(
                    "C014",
                    "Channel and AsyncStream elements must be transferable; synchronous Stream cannot cross this boundary",
                    span,
                ));
            }
            match kind {
                Type::List(inner)
                | Type::Optional(inner)
                | Type::Channel(inner)
                | Type::AsyncStream(inner)
                | Type::Stream(inner) => pending.push(inner),
                Type::Map(key, value) | Type::MapEntry(key, value) => {
                    pending.extend([key.as_ref(), value.as_ref()])
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn validate_map(kind: &Type, definitions: &[Definition], span: Span) -> Result<(), Diagnostic> {
    let (Type::Map(key, _) | Type::MapEntry(key, _)) = kind else {
        return Ok(());
    };
    let valid = match key.as_ref() {
        Type::Bool | Type::Int | Type::Text | Type::Uuid | Type::Id | Type::ModelId(_) => true,
        Type::Named(index) => matches!(&definitions[*index].shape, Shape::Choice(variants)
            if variants.iter().all(|variant| variant.fields.is_empty())),
        _ => false,
    };
    if !valid {
        return Err(Diagnostic::new("C005", "invalid Map key type", span));
    }
    Ok(())
}
