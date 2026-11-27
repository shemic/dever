//! 外部进程直接生成具体参数和结果；失败仍受 Port 的名义错误合同约束。
use super::*;

pub(in crate::compiler::check::program) fn check(
    signature: &Signature,
    checker: &mut Checker<'_>,
    entry: &str,
    timeout_ms: u64,
    output_limit: usize,
) -> Result<Body, Diagnostic> {
    let span = signature.span;
    if checker.types.module(span.source).role != Role::Adapter {
        return Err(Diagnostic::new(
            "C003",
            "external belongs in an Adapter",
            span,
        ));
    }
    let error = checker
        .types
        .named("dever.process.Error", span.source)
        .expect("bundled process error");
    checker.failures.insert(Failure::Choice(error, 0));
    let args = signature
        .inputs
        .iter()
        .enumerate()
        .map(|(local, field)| Expression {
            kind: ExpressionKind::Variable(local),
            value_type: field.kind.clone(),
            range: None,
            known_bool: None,
            span,
        })
        .collect();
    let value = Expression {
        kind: ExpressionKind::Builtin(
            Builtin::Command {
                entry: entry.into(),
                timeout_ms,
                output_limit,
                error,
            },
            args,
        ),
        value_type: signature.outputs[0].kind.clone(),
        range: None,
        known_bool: None,
        span,
    };
    let local = checker.locals.len();
    checker.locals.push(signature.outputs[0].clone());
    Ok(Body::Statements {
        statements: vec![Statement::Assign { local, value }],
        outputs: vec![local],
        flow: Some(vec![FlowStep {
            parallel: None,
            kind: StepKind::Port,
            span,
        }]),
    })
}
