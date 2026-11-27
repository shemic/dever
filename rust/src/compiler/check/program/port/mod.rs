//! 实现签名逐项符合 Port，实际失败只能来自声明集合；间接调用也已计入摘要。
use super::*;
mod command;
mod worker;
pub(super) use command::check as command;
pub(super) use worker::check as worker;

pub(super) fn check(
    contract: &ast::Function,
    types: &Types<'_>,
    signature: &Signature,
    failures: &BTreeSet<Failure>,
) -> Result<(), Diagnostic> {
    for (declared, actual) in [
        (&contract.inputs, &signature.inputs),
        (&contract.outputs, &signature.outputs),
    ] {
        let expected = types.fields(declared)?;
        if expected.len() != actual.len()
            || expected.iter().zip(actual).any(|(a, b)| {
                a.name != b.name || a.kind != b.kind || a.range != b.range || a.private != b.private
            })
        {
            let mut error = Diagnostic::new(
                "C005",
                "Adapter signature must exactly match its Port",
                signature.span,
            );
            error
                .related
                .push((contract.span, "declared Port signature".into()));
            return Err(error);
        }
    }
    let mut allowed = BTreeSet::new();
    if let Some(reference) = &contract.fails {
        let Type::Named(index) = types.reference(reference)? else {
            return Err(Diagnostic::new(
                "C005",
                "Port fails requires an error choice",
                reference.span,
            ));
        };
        let Shape::Choice(variants) = &types.definitions[index].shape else {
            return Err(Diagnostic::new(
                "C005",
                "Port fails requires an error choice",
                reference.span,
            ));
        };
        allowed.extend(
            variants
                .iter()
                .enumerate()
                .filter(|(_, variant)| variant.error)
                .map(|(variant, _)| Failure::Choice(index, variant)),
        );
        if allowed.is_empty() {
            return Err(Diagnostic::new(
                "C005",
                "Port fails choice has no error variants",
                reference.span,
            ));
        }
    }
    if !failures.is_subset(&allowed) {
        let mut error = Diagnostic::new(
            "C011",
            "Adapter can only propagate failures declared by its Port",
            signature.span,
        );
        error
            .related
            .push((contract.span, "allowed failures".into()));
        return Err(error);
    }
    Ok(())
}

/// 每个候选仍用自身完整失败摘要；多输出调用在每条分支只执行一次。
pub(super) fn dispatch(
    index: usize,
    signature: &Signature,
    checker: &mut Checker<'_>,
) -> Result<Body, Diagnostic> {
    let module = checker.types.module(signature.span.source);
    let mut variants = Vec::new();
    for &target in &checker.calls.dispatches[&index] {
        let function = checker.functions[target].as_ref().unwrap();
        let implementation = checker.types.module(function.signature.span.source);
        let arguments = signature
            .inputs
            .iter()
            .enumerate()
            .map(|(index, field)| Expression {
                kind: ExpressionKind::Variable(index),
                value_type: field.kind.clone(),
                range: field.guaranteed_range(),
                known_bool: None,
                span: function.signature.inputs[index].span,
            })
            .collect();
        let value_type = match function.signature.outputs.as_slice() {
            [] => Type::Unit,
            [field] => field.kind.clone(),
            _ => Type::Outputs(target),
        };
        checker.failures.extend(&function.failures);
        checker.unknown_failures |= function.unknown_failures;
        variants.push(AdapterVariant {
            name: implementation
                .topic
                .clone()
                .unwrap_or_else(|| "default".into()),
            setting: checker
                .constants
                .settings
                .iter()
                .position(|s| s.adapter && s.field.span.source == function.signature.span.source),
            call: Expression {
                kind: ExpressionKind::Call(target, arguments),
                value_type,
                range: None,
                known_bool: None,
                span: function.signature.span,
            },
        });
    }
    variants.sort_by(|a, b| a.name.cmp(&b.name));
    let mut names = HashSet::new();
    if variants.iter().any(|variant| !names.insert(&variant.name)) {
        return Err(Diagnostic::new(
            "C001",
            "Adapter implementation names must be distinct (adapter.dever uses default)",
            signature.span,
        ));
    }
    Ok(Body::Dispatch(Dispatch {
        group: format!("{}.{}", module.component, module.domain),
        variants,
    }))
}

pub(super) fn setting(index: usize, checker: &Checker<'_>) -> Option<usize> {
    let source = checker.calls.functions[index].span.source;
    let selected = checker
        .calls
        .dispatches
        .values()
        .flatten()
        .any(|&target| checker.calls.functions[target].span.source == source);
    if !selected {
        return None;
    }
    checker
        .setting_references
        .iter()
        .map(|(setting, _)| *setting)
        .find(|&setting| checker.constants.settings[setting].adapter)
        .or_else(|| {
            checker.calls.outgoing[index].iter().find_map(|&edge| {
                checker.functions[checker.calls.edges[edge].target]
                    .as_ref()
                    .unwrap()
                    .adapter_setting
            })
        })
}
