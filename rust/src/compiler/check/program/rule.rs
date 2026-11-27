//! 每行使用独立的输入事实和载荷绑定，输出格不能读取同排其他输出。

use super::*;
use crate::compiler::check::rules;

pub(super) fn check(
    checker: &mut Checker<'_>,
    declaration: &ast::Function,
    signature: &Signature,
    source: &ast::Rule,
) -> Result<Body, Diagnostic> {
    let resolved = rules::resolve(declaration, source, checker.types)?;
    let locals = (0..signature.inputs.len()).collect::<Vec<_>>();
    Ok(Body::Rule(branches(
        checker,
        source,
        resolved,
        &locals,
        Some(&signature.outputs),
        None,
    )?))
}

pub(in crate::compiler::check) fn inline(
    checker: &mut Checker<'_>,
    source: &ast::Rule,
    expected: Option<&Type>,
    span: Span,
) -> Result<Expression, Diagnostic> {
    let mut selectors = Vec::new();
    let mut locals = Vec::new();
    let mut inputs = Vec::new();
    for (name, at) in &source.header {
        let &local = checker
            .names
            .get(name)
            .ok_or_else(|| Diagnostic::new("C004", format!("unknown rule selector {name}"), *at))?;
        locals.push(local);
        let value = checker.variable(local, *at);
        let mut field = checker.locals[local].clone();
        field.range = value.range;
        inputs.push(field);
        selectors.push(value);
    }
    let resolved = rules::resolve_rows(inputs, source, false, checker.types, span)?;
    let rows = branches(checker, source, resolved, &locals, None, expected)?;
    let values = rows
        .iter()
        .map(|r| &r.results[0])
        .filter(|v| v.value_type != Type::Never);
    let mut kind = Type::Never;
    let mut range = None;
    for (i, value) in values.enumerate() {
        if i == 0 {
            kind = value.value_type.clone();
            range = value.range;
        } else if value.value_type != kind {
            return Err(Diagnostic::new(
                "C005",
                "rule branches must return the same type",
                value.span,
            ));
        } else {
            range = range.zip(value.range).map(|(a, b)| a.hull(b));
        }
    }
    Ok(Expression {
        kind: ExpressionKind::Rule { selectors, rows },
        value_type: kind,
        known_bool: None,
        range,
        span,
    })
}

fn branches(
    checker: &mut Checker<'_>,
    source: &ast::Rule,
    resolved: rules::RuleConditions,
    locals: &[usize],
    outputs: Option<&[Field]>,
    expected: Option<&Type>,
) -> Result<Vec<RuleRow>, Diagnostic> {
    let scope = (
        checker.names.clone(),
        checker.ranges.clone(),
        checker.bools.clone(),
        checker.variants.clone(),
    );
    let mut rows = Vec::new();
    for ((row, conditions), facts) in source.rows.iter().zip(resolved.rows).zip(resolved.facts) {
        checker.names.clone_from(&scope.0);
        checker.ranges.clone_from(&scope.1);
        checker.bools.clone_from(&scope.2);
        checker.variants.clone_from(&scope.3);
        let mut bindings = Vec::new();
        let mut present = Vec::new();
        for (column, condition) in conditions.iter().enumerate() {
            let input = locals[column];
            let input_type = &resolved.inputs[column].kind;
            let fact = &facts[column];
            let mut variable = input;
            if fact.present
                && let Type::Optional(inner) = input_type
            {
                variable = checker.bind(
                    resolved.inputs[column].name.clone(),
                    inner.as_ref().clone(),
                    None,
                    None,
                    condition.span,
                );
                present.push(PresentInput {
                    input,
                    local: variable,
                });
            }
            if let Some(range) = fact.range {
                checker.ranges.insert(variable, range);
            }
            if let Some(value) = fact.boolean {
                checker.bools.insert(variable, value);
            }
            let kind = match input_type {
                Type::Optional(inner) => inner.as_ref(),
                other => other,
            };
            if let Type::Named(definition) = kind
                && matches!(
                    &checker.types.definitions[*definition].shape,
                    Shape::Choice(_)
                )
            {
                if let Some(variants) = &fact.variants {
                    checker.variants.insert(variable, variants.clone());
                }
                bindings.extend(bind_payloads(checker, input, condition));
            }
        }
        let mut results = Vec::new();
        for (column, expression) in row.results.iter().enumerate() {
            let Some(expression) = expression else {
                continue;
            };
            let value = match outputs.and_then(|fields| fields.get(column)) {
                Some(field) => checker.field_value(expression, field)?,
                None => checker.expression(expression, expected)?,
            };
            if outputs.is_some_and(<[_]>::is_empty)
                && !matches!(value.value_type, Type::Unit | Type::Never)
            {
                let can_discard = matches!(value.kind, ExpressionKind::Call(target, _) if !checker.functions[target].as_ref().expect("checked callee").failures.is_empty());
                if !can_discard && value.effects(checker.functions).pure() {
                    return Err(Diagnostic::new(
                        "C005",
                        "discarding a pure infallible value is unused computation",
                        expression.span,
                    ));
                }
            }
            results.push(value);
        }
        if outputs.is_some_and(|fields| results.len() < fields.len())
            && !results.iter().any(|value| value.value_type == Type::Never)
        {
            return Err(Diagnostic::new(
                "C009",
                "a successful row must provide every output",
                row.span,
            ));
        }
        rows.push(RuleRow {
            name: row.name.as_ref().map(|(name, _)| name.clone()),
            conditions,
            facts,
            bindings,
            present,
            results,
            span: row.span,
        });
    }
    (
        checker.names,
        checker.ranges,
        checker.bools,
        checker.variants,
    ) = scope;
    Ok(rows)
}

pub(super) fn bind_payloads(
    checker: &mut Checker<'_>,
    input: usize,
    condition: &Condition,
) -> Vec<Binding> {
    let kind = match &checker.locals[input].kind {
        Type::Optional(inner) => inner.as_ref(),
        kind => kind,
    };
    let mut bindings = Vec::new();
    if let Type::Named(definition) = kind
        && let Shape::Choice(variants) = &checker.types.definitions[*definition].shape
        && let Pattern::Variant(index, names) = &condition.alternatives[0]
        && !names.is_empty()
    {
        let mut fields = variants[*index].fields.clone();
        // 同格候选共享绑定，但只能使用所有候选都成立的范围。
        for pattern in condition.alternatives.iter().skip(1) {
            let Pattern::Variant(other, _) = pattern else {
                unreachable!("checked payload alternatives")
            };
            for (field, alternative) in fields.iter_mut().zip(&variants[*other].fields) {
                field.range = field
                    .guaranteed_range()
                    .zip(alternative.guaranteed_range())
                    .map(|(a, b)| a.hull(b));
            }
        }
        for (field, (name, value)) in names.iter().zip(fields).enumerate() {
            let local = checker.bind(name.clone(), value.kind, value.range, None, condition.span);
            bindings.push(Binding {
                input,
                field,
                local,
            });
        }
    }
    bindings
}
