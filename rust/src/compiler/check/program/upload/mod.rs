//! Upload 只有一个所有者；正常路径恰好消费，失败和取消由 Rust 析构回收。
use super::*;
use crate::syntax::source::Span;

pub(super) fn check(
    signature: &Signature,
    body: &Body,
    checker: &Checker<'_>,
) -> Result<(), Diagnostic> {
    let inputs = signature
        .inputs
        .iter()
        .enumerate()
        .filter(|(_, f)| f.kind == Type::Upload)
        .map(|(i, _)| i)
        .collect::<BTreeSet<_>>();
    if signature.outputs.iter().any(|f| f.kind == Type::Upload) {
        return Err(error(signature.span, "Upload cannot be returned"));
    }
    if inputs.is_empty() {
        return Ok(());
    }
    let module = checker.types.module(signature.span.source);
    if inputs.len() > 1
        || (!inputs.is_empty() && !matches!(module.role, Role::App | Role::Adapter | Role::Port))
    {
        return Err(error(
            signature.span,
            "Upload requires one top-level App or Port/Adapter input",
        ));
    }
    if matches!(body, Body::Contract) {
        return Ok(());
    }
    let check_path = |values: Vec<&Expression>| {
        let mut live = inputs.clone();
        for value in values {
            expression(value, &mut live, checker)?;
            if value.value_type == Type::Never {
                return Ok(());
            }
        }
        if !live.is_empty() {
            return Err(error(
                signature.span,
                "Upload must be closed or consumed by its Port before normal exit",
            ));
        }
        Ok(())
    };
    match body {
        Body::Statements {
            statements, flow, ..
        } => {
            if let Some(steps) = flow {
                let mut start = 0;
                while start < steps.len() {
                    let end = FlowStep::end(steps, start);
                    let mut seen = BTreeSet::new();
                    for statement in &statements[start..end] {
                        let mut used = BTreeSet::new();
                        statement.value().visit(&mut |value| {
                            if value.value_type == Type::Upload
                                && let ExpressionKind::Variable(local) = value.kind
                            {
                                used.insert(local);
                            }
                            true
                        });
                        if used.iter().any(|local| !seen.insert(*local)) {
                            return Err(error(
                                statement.value().span,
                                "parallel steps cannot share an Upload",
                            ));
                        }
                    }
                    start = end;
                }
            }
            check_path(statements.iter().map(Statement::value).collect())
        }
        Body::Rule(rows) => {
            for row in rows {
                check_path(row.results.iter().collect())?;
            }
            Ok(())
        }
        Body::Dispatch(dispatch) => {
            for variant in &dispatch.variants {
                check_path(vec![&variant.call])?;
            }
            Ok(())
        }
        Body::Loop(iteration) => {
            if !inputs.is_empty() {
                return Err(error(
                    signature.span,
                    "Upload cannot be consumed inside a loop",
                ));
            }
            check_path(iteration.expressions().collect())
        }
        Body::Contract => unreachable!(),
    }
}

fn expression(
    value: &Expression,
    live: &mut BTreeSet<usize>,
    checker: &Checker<'_>,
) -> Result<(), Diagnostic> {
    let mut result = Ok(());
    value.visit(&mut |node| {
        if result.is_err() {
            return false;
        }
        if let ExpressionKind::Field(base, _) = &node.kind
            && base.value_type == Type::Upload
        {
            result = resource(base, live, false);
            return false;
        }
        let arguments = match &node.kind {
            ExpressionKind::Call(target, args)
                if args.iter().any(|a| a.value_type == Type::Upload) =>
            {
                let caller = checker.types.module(value.span.source);
                let target = checker
                    .types
                    .module(checker.calls.functions[*target].span.source);
                let storage = target.bundled_library() && target.domain == "storage";
                let allowed = if storage {
                    caller.role == Role::Adapter
                } else {
                    caller.same_domain(target) && target.role == Role::Adapter
                };
                if !allowed {
                    result = Err(error(
                        node.span,
                        "Upload may only pass to its own Port; storage.put belongs in Adapter",
                    ));
                    return false;
                }
                Some(args)
            }
            ExpressionKind::Builtin(
                Builtin::Standard(StandardOp::UploadClose | StandardOp::UploadPut),
                args,
            ) => Some(args),
            _ => None,
        };
        if let Some(args) = arguments {
            for arg in args {
                result = if arg.value_type == Type::Upload {
                    resource(arg, live, true)
                } else {
                    expression(arg, live, checker)
                };
                if result.is_err() {
                    break;
                }
            }
            return false;
        }
        if node.value_type == Type::Upload {
            result = Err(error(
                node.span,
                "Upload cannot be copied, aliased, captured or passed to a task",
            ));
            return false;
        }
        true
    });
    result
}
fn resource(
    value: &Expression,
    live: &mut BTreeSet<usize>,
    consume: bool,
) -> Result<(), Diagnostic> {
    let ExpressionKind::Variable(local) = value.kind else {
        return Err(error(value.span, "Upload must be its original parameter"));
    };
    if if consume {
        !live.remove(&local)
    } else {
        !live.contains(&local)
    } {
        return Err(error(value.span, "Upload was already consumed"));
    }
    Ok(())
}
fn error(span: Span, message: &str) -> Diagnostic {
    Diagnostic::new("C014", message, span)
}
