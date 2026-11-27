//! 局部赋值生成新版本；输入只读，输出必须明确赋值，检查成功后的事实继续使用。

use super::*;
use crate::syntax::{
    names::{self, Style},
    source::Span,
};

pub(super) fn check<'a>(
    checker: &mut Checker<'_>,
    signature: &Signature,
    statements: impl IntoIterator<Item = &'a ast::Statement>,
    flow: Option<&[ast::FlowStep]>,
) -> Result<Body, Diagnostic> {
    let mut checked = Vec::new();
    let mut terminated = false;
    for (position, statement) in statements.into_iter().enumerate() {
        let same_group = flow.is_some_and(|steps| {
            position > 0
                && steps[position].parallel.is_some()
                && steps[position].parallel == steps[position - 1].parallel
        });
        if terminated && !same_group {
            return Err(Diagnostic::new(
                "C012",
                "unreachable statement after unconditional failure",
                signature.span,
            ));
        }
        match statement {
            ast::Statement::Assign {
                target,
                kind,
                value,
                span,
            } => {
                let ast::ExpressionKind::Name(name) = &target.kind else {
                    update_field(checker, signature, target, kind, value, *span, &mut checked)?;
                    continue;
                };
                names::validate(name, Style::Value, target.span)?;
                if flow.is_some() && checker.names.contains_key(name) {
                    return Err(Diagnostic::new(
                        "C005",
                        "flow bindings must be new and cannot shadow inputs",
                        target.span,
                    ));
                }
                if signature.inputs.iter().any(|input| input.name == *name) {
                    return Err(Diagnostic::new(
                        "C005",
                        "input parameters are read-only",
                        target.span,
                    ));
                }
                let declaration = checker.contracts.get(name).cloned();
                let annotation = kind
                    .as_ref()
                    .map(|kind| {
                        checker.types.fields(&[ast::Field {
                            modifiers: Vec::new(),
                            name: name.clone(),
                            kind: kind.clone(),
                            private: false,
                            span: *span,
                        }])
                    })
                    .transpose()?
                    .map(|mut fields| fields.remove(0));
                if let (Some(declared), Some(annotation)) = (&declaration, &annotation)
                    && (declared.kind != annotation.kind || declared.range != annotation.range)
                {
                    return Err(Diagnostic::new(
                        "C005",
                        "assignment annotation changes an existing type",
                        *span,
                    ));
                }
                if let Some(field) = &annotation {
                    checker.contracts.insert(name.clone(), field.clone());
                }
                let value = match annotation.as_ref().or(declaration.as_ref()) {
                    Some(field) => checker.field_value(value, field)?,
                    None => checker.expression(value, None)?,
                };
                if matches!(value.value_type, Type::Unit | Type::Null) {
                    return Err(Diagnostic::new(
                        "C005",
                        "assignment needs a concrete value type",
                        value.span,
                    ));
                }
                terminated |= value.value_type == Type::Never;
                checker
                    .contracts
                    .entry(name.clone())
                    .or_insert_with(|| Field {
                        model: None,
                        name: name.clone(),
                        kind: value.value_type.clone(),
                        range: None,
                        private: false,
                        span: *span,
                    });
                let local = checker.bind(
                    name.clone(),
                    value.value_type.clone(),
                    value.range,
                    value.known_bool,
                    *span,
                );
                checked.push(Statement::Assign { local, value });
            }
            ast::Statement::Check {
                condition,
                error,
                span,
            } => {
                let condition = checker.expression(condition, Some(&Type::Bool))?;
                // 模板已按声明合同检查；实际 handler 的更强保证可消去该实例的守卫。
                // 原始源码和抽象模板仍拒绝恒真检查，不让合法的较强回调破坏可替换性。
                if condition.known_bool == Some(true)
                    && checker.caller < checker.calls.concrete
                    && signature.name != signature.source_name
                {
                    checked.push(Statement::Action(condition));
                    continue;
                }
                let error = checker.expression(error, None)?;
                let error = checker.error(error)?;
                if let Some(known) = condition.known_bool {
                    return Err(Diagnostic::new(
                        "C012",
                        if known {
                            "check is already guaranteed; remove the redundant check"
                        } else {
                            "check always fails"
                        },
                        *span,
                    ));
                }
                if let Some((original, inner, value)) = nonnull(&condition) {
                    let local = checker.bind(
                        checker.locals[original].name.clone(),
                        inner.clone(),
                        None,
                        None,
                        *span,
                    );
                    checked.push(Statement::NonNull {
                        value: value.clone(),
                        local,
                        error,
                    });
                } else {
                    refine(checker, &condition);
                    checked.push(Statement::Check { condition, error });
                }
            }
            ast::Statement::Action(value) => {
                let value = checker.expression(value, None)?;
                let discard = flow.is_some()
                    && (!value.effects(checker.functions).pure()
                        || matches!(&value.kind, ExpressionKind::Call(target, _)
                    if checker.functions[*target].as_ref().is_some_and(|f| !f.failures.is_empty() || f.unknown_failures)));
                if !matches!(value.value_type, Type::Unit | Type::Never) && !discard {
                    return Err(Diagnostic::new(
                        "C005",
                        if flow.is_some() {
                            "discarded flow steps require an effect or a fallible call"
                        } else {
                            "ordinary function actions require a zero-output call"
                        },
                        value.span,
                    ));
                }
                terminated |= value.value_type == Type::Never;
                checked.push(Statement::Action(value));
            }
        }
    }
    let outputs = if terminated {
        Vec::new()
    } else {
        signature
            .outputs
            .iter()
            .map(|output| {
                checker.names.get(&output.name).copied().ok_or_else(|| {
                    Diagnostic::new(
                        "C005",
                        format!("output {} is not assigned", output.name),
                        signature.span,
                    )
                })
            })
            .collect::<Result<_, _>>()?
    };
    Ok(Body::Statements {
        statements: checked,
        outputs,
        flow: None,
    })
}

fn update_field(
    checker: &mut Checker<'_>,
    signature: &Signature,
    target: &ast::Expression,
    kind: &Option<ast::TypeRef>,
    value: &ast::Expression,
    span: Span,
    checked: &mut Vec<Statement>,
) -> Result<(), Diagnostic> {
    let ast::ExpressionKind::Field(base, name) = &target.kind else {
        return Err(Diagnostic::new(
            "C005",
            "assignment target must be a local value or its field",
            target.span,
        ));
    };
    let ast::ExpressionKind::Name(local_name) = &base.kind else {
        return Err(Diagnostic::new(
            "C005",
            "field assignment requires a named local record",
            target.span,
        ));
    };
    if kind.is_some()
        || signature
            .inputs
            .iter()
            .any(|input| input.name == *local_name)
    {
        return Err(Diagnostic::new(
            "C005",
            "input fields are read-only; copy to a local value before changing fields",
            target.span,
        ));
    }
    let base = checker.expression(base, None)?;
    if !matches!(base.value_type, Type::Named(_) | Type::MapEntry(_, _)) {
        return Err(Diagnostic::new(
            "C005",
            "field assignment requires a record",
            target.span,
        ));
    }
    let (field, contract) = checker.member(&base.value_type, name, target.span)?;
    let value = checker.field_value(value, &contract)?;
    let value_type = base.value_type.clone();
    let value = Expression {
        kind: ExpressionKind::UpdateField(Box::new(base), field, Box::new(value)),
        value_type,
        range: None,
        known_bool: None,
        span,
    };
    let local = checker.bind(
        local_name.clone(),
        value.value_type.clone(),
        None,
        None,
        span,
    );
    checked.push(Statement::Assign { local, value });
    Ok(())
}

fn nonnull(condition: &Expression) -> Option<(usize, &Type, &Expression)> {
    let ExpressionKind::Binary(Binary::NotEqual, left, right) = &condition.kind else {
        return None;
    };
    let value = if matches!(left.kind, ExpressionKind::Null) {
        right
    } else if matches!(right.kind, ExpressionKind::Null) {
        left
    } else {
        return None;
    };
    match (&value.kind, &value.value_type) {
        (ExpressionKind::Variable(local), Type::Optional(inner)) => {
            Some((*local, inner.as_ref(), value.as_ref()))
        }
        _ => None,
    }
}

fn refine(checker: &mut Checker<'_>, condition: &Expression) {
    if let ExpressionKind::Variable(local) = condition.kind {
        checker.bools.insert(local, true);
        return;
    }
    if let ExpressionKind::Unary(Unary::Not, value) = &condition.kind
        && let ExpressionKind::Variable(local) = value.kind
    {
        checker.bools.insert(local, false);
        return;
    }
    let ExpressionKind::Binary(operation, left, right) = &condition.kind else {
        return;
    };
    if *operation == Binary::And {
        refine(checker, left);
        refine(checker, right);
        return;
    }
    let ExpressionKind::Variable(local) = left.kind else {
        return;
    };
    if !matches!(left.value_type, Type::Int | Type::Decimal) {
        return;
    }
    let Some(point) = right.range.filter(|range| range.minimum == range.maximum) else {
        return;
    };
    let current = left
        .range
        .unwrap_or_else(|| numeric::Range::full(&left.value_type));
    let operator = match operation {
        Binary::Less => "<",
        Binary::LessEqual => "<=",
        Binary::Greater => ">",
        Binary::GreaterEqual => ">=",
        Binary::Equal => {
            checker.ranges.insert(local, point);
            return;
        }
        _ => return,
    };
    let bound = numeric::Bound {
        operator: operator.into(),
        value: point.minimum,
    };
    if let Some(range) = numeric::Range::bounds(&left.value_type, &[bound]) {
        let minimum = if current.minimum > range.minimum {
            current.minimum
        } else {
            range.minimum
        };
        let maximum = if current.maximum < range.maximum {
            current.maximum
        } else {
            range.maximum
        };
        checker
            .ranges
            .insert(local, numeric::Range { minimum, maximum });
    }
}
