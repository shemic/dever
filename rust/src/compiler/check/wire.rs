//! 入口只接受明确的 wire 类型，私有字段和带载荷 choice 不泄露到协议。

use crate::compiler::model::*;
use crate::syntax::{diagnostic::Diagnostic, source::Span};
use std::collections::BTreeSet;

pub fn signature(
    signature: &Signature,
    definitions: &[Definition],
    span: Span,
    upload: bool,
) -> Result<(), Diagnostic> {
    let mut seen = BTreeSet::new();
    for field in signature
        .inputs
        .iter()
        .filter(|f| !upload || f.kind != Type::Upload)
    {
        collect_types(&field.kind, definitions, span, &mut seen)?;
    }
    let mut seen = BTreeSet::new();
    for field in &signature.outputs {
        output(&field.kind, definitions, span, &mut seen)?;
    }
    Ok(())
}

pub fn collect(
    kind: &Type,
    program: &Program,
    span: Span,
    seen: &mut BTreeSet<usize>,
) -> Result<(), Diagnostic> {
    collect_types(kind, &program.definitions, span, seen)
}

pub(super) fn collect_types(
    kind: &Type,
    definitions: &[Definition],
    span: Span,
    seen: &mut BTreeSet<usize>,
) -> Result<(), Diagnostic> {
    types(kind, definitions, span, seen, true)
}

pub(super) fn output(
    kind: &Type,
    definitions: &[Definition],
    span: Span,
    seen: &mut BTreeSet<usize>,
) -> Result<(), Diagnostic> {
    types(kind, definitions, span, seen, false)
}

fn types(
    kind: &Type,
    definitions: &[Definition],
    span: Span,
    seen: &mut BTreeSet<usize>,
    allow_secret: bool,
) -> Result<(), Diagnostic> {
    // 每个待查类型带上它所在的“记录.字段”，报错时指出具体位置，而不是只指向整个入口。
    let mut pending = vec![(kind, None::<String>)];
    while let Some((kind, field)) = pending.pop() {
        match kind {
            Type::Secret if !allow_secret => {
                return Err(Diagnostic::new(
                    "C005",
                    "Secret cannot be encoded or output",
                    span,
                ));
            }
            Type::Bool
            | Type::Int
            | Type::Float
            | Type::Decimal
            | Type::Text
            | Type::Json
            | Type::Secret
            | Type::Uuid
            | Type::Id
            | Type::ModelId(_)
            | Type::DateTime
            | Type::Date
            | Type::Time
            | Type::Duration => {}
            Type::List(inner) | Type::Optional(inner) => pending.push((inner, field)),
            Type::Named(index) if seen.insert(*index) => match &definitions[*index].shape {
                Shape::Record(_) => {
                    for item in definitions[*index].columns() {
                        let place = format!("{}.{}", definitions[*index].name, item.name);
                        if item.private {
                            return Err(Diagnostic::new(
                                "C006",
                                format!("private field `{place}` cannot cross a wire boundary"),
                                span,
                            ));
                        }
                        pending.push((&item.kind, Some(place)));
                    }
                }
                Shape::Choice(variants)
                    if variants
                        .iter()
                        .all(|variant| !variant.error && variant.fields.is_empty()) => {}
                Shape::Choice(_) => {
                    let name = &definitions[*index].name;
                    let place = field.unwrap_or_else(|| name.clone());
                    let message = if definitions[*index].related {
                        format!(
                            "relation `{place}` cannot cross a wire boundary; return an explicit result record for loaded relations"
                        )
                    } else {
                        format!(
                            "`{place}` is a choice with payload or errors; only payload-free non-error choice can cross a wire boundary"
                        )
                    };
                    return Err(Diagnostic::new("C005", message, span));
                }
            },
            Type::Named(_) => {}
            _ => {
                return Err(Diagnostic::new(
                    "C005",
                    "type cannot cross a wire boundary",
                    span,
                ));
            }
        }
    }
    Ok(())
}

/// 只证明是否处于协议深度内；更深的可空结构交给单次解码中的真实深度计数。
pub fn shallow(fields: &[Field], program: &Program) -> bool {
    let mut pending = fields
        .iter()
        .map(|field| (&field.kind, 1))
        .collect::<Vec<_>>();
    let mut visited = vec![0; program.definitions.len()];
    while let Some((kind, depth)) = pending.pop() {
        match kind {
            Type::Json => return false,
            Type::Optional(inner) => pending.push((inner, depth)),
            Type::List(inner) => {
                if depth == 64 {
                    return false;
                }
                pending.push((inner, depth + 1));
            }
            Type::Named(index) if depth > visited[*index] => {
                visited[*index] = depth;
                if let Shape::Record(_) = &program.definitions[*index].shape {
                    if depth == 64 {
                        return false;
                    }
                    pending.extend(
                        program.definitions[*index]
                            .columns()
                            .iter()
                            .map(|field| (&field.kind, depth + 1)),
                    );
                }
            }
            _ => {}
        }
    }
    true
}

pub fn dynamic(kind: &Type, definitions: &[Definition]) -> bool {
    let mut pending = vec![kind];
    let mut seen = BTreeSet::new();
    while let Some(kind) = pending.pop() {
        match kind {
            Type::Json => return true,
            Type::List(inner) | Type::Optional(inner) => pending.push(inner),
            Type::Named(index) if seen.insert(*index) => {
                if let Shape::Record(_) = &definitions[*index].shape {
                    pending.extend(
                        definitions[*index]
                            .columns()
                            .iter()
                            .map(|field| &field.kind),
                    );
                }
            }
            _ => {}
        }
    }
    false
}
