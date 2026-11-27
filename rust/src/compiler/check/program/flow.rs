//! 顺序流使用相同的语句、范围和失败分析；这里只检查行绑定与声明种类。

use super::*;

pub(super) fn check(
    checker: &mut Checker<'_>,
    signature: &Signature,
    steps: &[ast::FlowStep],
) -> Result<Body, Diagnostic> {
    groups(steps)?;
    let mut body = statements::check(
        checker,
        signature,
        steps.iter().map(|step| &step.statement),
        Some(steps),
    )?;
    let Body::Statements {
        statements, flow, ..
    } = &mut body
    else {
        unreachable!()
    };
    let mut rows = Vec::with_capacity(steps.len());
    for (step, statement) in steps.iter().zip(statements.iter()) {
        let kind = if matches!(step.statement, ast::Statement::Check { .. }) {
            StepKind::Check
        } else {
            let value = match statement {
                Statement::Assign { value, .. } | Statement::Action(value) => value,
                _ => unreachable!("checked expression step"),
            };
            kind(checker, value)
        };
        if step.kind.is_some_and(|declared| declared != kind) {
            return Err(Diagnostic::new(
                "C005",
                format!("flow step kind must be {}", kind.name()),
                step.kind_span,
            ));
        }
        rows.push(FlowStep {
            parallel: step.parallel.clone(),
            kind,
            span: step.span,
        });
    }
    dependencies(statements, &rows)?;
    *flow = Some(rows);
    Ok(body)
}

fn kind(checker: &Checker<'_>, value: &Expression) -> StepKind {
    let value = match &value.kind {
        ExpressionKind::Capture(capture) => &capture.call,
        _ => value,
    };
    match &value.kind {
        ExpressionKind::Rule { .. } => return StepKind::Rule,
        ExpressionKind::Loop(_) => return StepKind::Loop,
        _ => {}
    }
    if matches!(
        value.kind,
        ExpressionKind::Builtin(Builtin::Database { .. }, _)
    ) {
        return StepKind::Model;
    }
    let ExpressionKind::Call(target, _) = value.kind else {
        return StepKind::Calc;
    };
    if checker.calls.ports.contains_key(&target) {
        return StepKind::Port;
    }
    let edge = &checker.calls.edges[checker.calls.by_span[&(checker.caller, value.span)]];
    if edge.through_handler {
        return StepKind::Calc;
    }
    match checker.functions[target]
        .as_ref()
        .expect("checked target")
        .body
    {
        Body::Rule(_) => StepKind::Rule,
        Body::Loop(_) => StepKind::Loop,
        Body::Statements { flow: Some(_), .. } => StepKind::Flow,
        Body::Dispatch(_) => StepKind::Port,
        Body::Statements { .. } | Body::Contract => StepKind::Calc,
    }
}

// 一组必须连续且至少两步；守卫只在明确的顺序位置建立事实。
fn groups(steps: &[ast::FlowStep]) -> Result<(), Diagnostic> {
    let mut seen = HashSet::new();
    let mut start = 0;
    while start < steps.len() {
        let Some(name) = &steps[start].parallel else {
            start += 1;
            continue;
        };
        crate::syntax::names::validate(
            name,
            crate::syntax::names::Style::Value,
            steps[start].span,
        )?;
        let end = start
            + steps[start..]
                .iter()
                .take_while(|step| step.parallel.as_ref() == Some(name))
                .count();
        if end - start < 2 || !seen.insert(name) {
            return Err(Diagnostic::new(
                "C013",
                "parallel group requires one contiguous segment of at least two steps",
                steps[start].span,
            ));
        }
        for step in &steps[start..end] {
            if matches!(step.statement, ast::Statement::Check { .. }) {
                return Err(Diagnostic::new(
                    "C013",
                    "parallel groups cannot contain check steps",
                    step.span,
                ));
            }
        }
        start = end;
    }
    Ok(())
}

fn dependencies(statements: &[Statement], steps: &[FlowStep]) -> Result<(), Diagnostic> {
    let mut start = 0;
    while start < steps.len() {
        let end = FlowStep::end(steps, start);
        if steps[start].parallel.is_some() {
            let locals = statements[start..end]
                .iter()
                .filter_map(|statement| match statement {
                    Statement::Assign { local, .. } => Some(*local),
                    _ => None,
                })
                .collect::<HashSet<_>>();
            for statement in &statements[start..end] {
                let mut invalid = None;
                statement.value().visit(&mut |value| {
                    if let ExpressionKind::Variable(local) = value.kind
                        && locals.contains(&local)
                    {
                        invalid = Some(value.span);
                    }
                    true
                });
                if let Some(span) = invalid {
                    return Err(Diagnostic::new(
                        "C013",
                        "parallel steps cannot read another result in the same group",
                        span,
                    ));
                }
            }
        }
        start = end;
    }
    Ok(())
}
