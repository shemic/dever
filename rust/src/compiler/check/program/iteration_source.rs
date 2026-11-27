//! 来源合同独立于各输出行；walk 的每次推进都是现有调用图中的具名调用。

use super::*;

pub(super) fn check(
    checker: &mut Checker<'_>,
    source: &ast::Expression,
) -> Result<(LoopSource, Type), Diagnostic> {
    if checker.calls.walks.contains(&(checker.caller, source.span)) {
        return walk(checker, source);
    }
    if let ast::ExpressionKind::Call(target, arguments) = &source.kind
        && target.path().as_deref() == Some("range")
        && !checker
            .calls
            .by_span
            .contains_key(&(checker.caller, source.span))
    {
        let [start, end] = arguments.as_slice() else {
            return Err(Diagnostic::new(
                "C005",
                "range requires start and end",
                source.span,
            ));
        };
        return Ok((
            LoopSource::Range(
                checker.expression(start, Some(&Type::Int))?,
                checker.expression(end, Some(&Type::Int))?,
            ),
            Type::Int,
        ));
    }
    let value = checker.expression(source, None)?;
    // 必定失败的具名调用仍有声明合同，用它检查不可达的循环体。
    let declared = if value.value_type == Type::Never
        && let ExpressionKind::Call(target, _) = &value.kind
    {
        match checker.functions[*target]
            .as_ref()
            .unwrap()
            .signature
            .outputs
            .as_slice()
        {
            [field] => Some(&field.kind),
            _ => None,
        }
    } else {
        Some(&value.value_type)
    };
    if declared == Some(&Type::Bytes) {
        return Ok((LoopSource::Bytes(value), Type::Int));
    }
    if let Some(Type::AsyncStream(item)) = declared {
        let kind = item.as_ref().clone();
        if matches!(&kind, Type::Named(index) if checker.types.definitions[*index].model.is_some())
        {
            let error = checker
                .types
                .named("dever.database.Error", source.span.source)
                .unwrap();
            checker
                .failures
                .extend((0..10).map(|variant| Failure::Choice(error, variant)));
        }
        return Ok((LoopSource::Stream(value), kind));
    }
    if let Some(Type::Stream(item)) = declared {
        let kind = item.as_ref().clone();
        return Ok((LoopSource::SyncStream(value), kind));
    }
    let Some(Type::List(item)) = declared else {
        return Err(Diagnostic::new(
            "C005",
            "loop source must be a List, Bytes, Stream, AsyncStream, range or walk",
            source.span,
        ));
    };
    let kind = item.as_ref().clone();
    Ok((LoopSource::List(value), kind))
}

fn walk(
    checker: &mut Checker<'_>,
    source: &ast::Expression,
) -> Result<(LoopSource, Type), Diagnostic> {
    let ast::ExpressionKind::Call(_, arguments) = &source.kind else {
        unreachable!("bound walk")
    };
    let edge = checker.calls.by_span[&(checker.caller, source.span)];
    let target = checker.calls.edges[edge].target;
    let function = checker.functions[target]
        .as_ref()
        .expect("checked walk step");
    let ([parameter], [output]) = (
        function.signature.inputs.as_slice(),
        function.signature.outputs.as_slice(),
    ) else {
        return Err(Diagnostic::new(
            "C005",
            "walk next requires one state input and one Walk output",
            arguments[1].span,
        ));
    };
    let Some((item, kind)) = checker.types.walk(&output.kind) else {
        return Err(Diagnostic::new(
            "C005",
            "walk next must return Walk<T, S>",
            arguments[1].span,
        ));
    };
    if *kind != parameter.kind {
        return Err(Diagnostic::new(
            "C005",
            "walk next must preserve its state type",
            arguments[1].span,
        ));
    }
    if let Some(required) = parameter.range
        && !required.contains(numeric::Range::full(kind))
    {
        return Err(Diagnostic::new(
            "C008",
            "walk state range must hold after every Next",
            arguments[1].span,
        ));
    }
    let seed = checker.field_value(&arguments[0], parameter)?;
    let state = checker.locals.len();
    checker.locals.push(Field {
        model: None,
        name: String::new(),
        kind: kind.clone(),
        range: None,
        private: false,
        span: source.span,
    });
    let update = Expression {
        kind: ExpressionKind::Call(target, vec![checker.variable(state, arguments[1].span)]),
        value_type: if function.failure_summary.output.is_none() {
            Type::Never
        } else {
            output.kind.clone()
        },
        range: None,
        known_bool: None,
        span: source.span,
    };
    checker.failures.extend(&function.failures);
    checker.unknown_failures |= function.unknown_failures;
    let Type::Named(definition) = output.kind else {
        unreachable!("concrete Walk choice")
    };
    Ok((
        LoopSource::Walk {
            seed,
            state,
            update,
            definition,
        },
        item.clone(),
    ))
}
