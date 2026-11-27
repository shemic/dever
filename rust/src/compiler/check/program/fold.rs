//! 初值使用输出合同；每轮只依赖累积状态合同，不把初值的字面量事实带进后续轮次。

use super::*;
use crate::syntax::names::{self, Style};

pub(super) fn check(
    checker: &mut Checker<'_>,
    source: &ast::Fold,
    row: &ast::LoopRow,
    field: &Field,
    seed: Expression,
    reserved: &HashSet<String>,
) -> Result<(Fold, Expression), Diagnostic> {
    names::validate(&source.accumulator, Style::Value, source.span)?;
    if reserved.contains(&source.accumulator) {
        return Err(Diagnostic::new(
            "C005",
            "fold accumulator cannot shadow inputs, outputs or row bindings",
            source.span,
        ));
    }
    let accumulator = checker.bind(
        source.accumulator.clone(),
        field.kind.clone(),
        field.range,
        None,
        source.span,
    );
    let value = checker.expression(row.value.as_ref().expect("parsed fold update"), None)?;
    let ExpressionKind::Call(target, _) = value.kind else {
        return Err(Diagnostic::new(
            "C005",
            "fold update must be a statically named function call",
            value.span,
        ));
    };
    let outputs = &checker.functions[target]
        .as_ref()
        .expect("checked update")
        .signature
        .outputs;
    let valid = if row.aggregate == Aggregate::Fold {
        outputs.len() == 1 && outputs[0].kind == field.kind
    } else {
        outputs.len() == 2
            && outputs[0].name == "acc"
            && outputs[0].kind == field.kind
            && outputs[1].name == "stop"
            && outputs[1].kind == Type::Bool
    };
    if !valid {
        return Err(Diagnostic::new(
            "C005",
            "fold update must return the state type; foldUntil requires (acc: S, stop: Bool)",
            value.span,
        ));
    }
    if let Some(required) = field.range
        && !outputs[0]
            .guaranteed_range()
            .is_some_and(|actual| required.contains(actual))
    {
        return Err(Diagnostic::new(
            "C008",
            "cannot prove fold update preserves the accumulator range",
            value.span,
        ));
    }
    Ok((Fold { accumulator, seed }, value))
}
