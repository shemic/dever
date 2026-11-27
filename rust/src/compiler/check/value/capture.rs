//! 捕获只改变被调用函数的失败出口，参数中的失败仍按原顺序向上传播。

use super::Checker;
use crate::compiler::model::*;
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};
use std::collections::BTreeSet;

impl Checker<'_> {
    pub(super) fn call(
        &mut self,
        target: usize,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let function = self.functions[target].as_ref().expect("checked callee");
        let edge = self.calls.by_span[&(self.caller, span)];
        let omitted = &self.calls.edges[edge].static_arguments;
        if arguments.len() - omitted.len() != function.signature.inputs.len() {
            return Err(Diagnostic::new(
                "C005",
                "function argument count differs",
                span,
            ));
        }
        let arguments = arguments
            .iter()
            .enumerate()
            .filter_map(|(index, value)| (!omitted.contains(&index)).then_some(value))
            .zip(&function.signature.inputs)
            .map(|(value, field)| {
                if function.signature.name == "dever.json.app.encode" {
                    let value = self.expression(value, None)?;
                    super::super::wire::output(
                        &value.value_type,
                        &self.types.definitions,
                        value.span,
                        &mut BTreeSet::new(),
                    )?;
                    Ok(Self::node(
                        ExpressionKind::Builtin(Builtin::Json(JsonOp::Encode), vec![value]),
                        field.kind.clone(),
                        span,
                    ))
                } else if function.signature.name == "dever.id.app.toText" {
                    let id = self.raw(value, Some(&Type::Id))?;
                    if matches!(id.value_type, Type::ModelId(_)) {
                        Ok(Self::node(
                            ExpressionKind::Builtin(
                                Builtin::Standard(StandardOp::IdFromText),
                                vec![id],
                            ),
                            Type::Id,
                            value.span,
                        ))
                    } else {
                        Self::coerce(id, &Type::Id)
                    }
                } else {
                    self.field_value(value, field)
                }
            })
            .collect::<Result<_, _>>()?;
        let (kind, range) = match function.signature.outputs.as_slice() {
            [] => (Type::Unit, None),
            [field] => (field.kind.clone(), field.guaranteed_range()),
            _ => (Type::Outputs(target), None),
        };
        let mut expression = Self::node(ExpressionKind::Call(target, arguments), kind, span);
        expression.range = range;
        Ok(expression)
    }

    pub(super) fn capture(
        &mut self,
        call: &ast::Expression,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let Some(Type::Named(definition)) = expected else {
            return Err(Diagnostic::new(
                "C005",
                "result requires a concrete choice from its use context",
                span,
            ));
        };
        let ast::ExpressionKind::Call(_, arguments) = &call.kind else {
            return Err(Diagnostic::new(
                "C005",
                "result requires a function call",
                span,
            ));
        };
        let Shape::Choice(variants) = &self.types.definitions[*definition].shape else {
            return Err(Diagnostic::new(
                "C005",
                "result target must be a choice",
                span,
            ));
        };
        let successes = variants
            .iter()
            .enumerate()
            .filter(|(_, variant)| !variant.error)
            .collect::<Vec<_>>();
        let [(success, variant)] = successes.as_slice() else {
            return Err(Diagnostic::new(
                "C005",
                "result requires exactly one success branch",
                span,
            ));
        };
        let (checked, outputs, failures) = if let Some(&edge) =
            self.calls.by_span.get(&(self.caller, call.span))
        {
            let target = self.calls.edges[edge].target;
            let function = self.functions[target].as_ref().expect("checked callee");
            if function.failures.is_empty() && !function.unknown_failures {
                return Err(Diagnostic::new(
                    "C012",
                    "result on an infallible call is redundant",
                    span,
                ));
            }
            let outputs = function.signature.outputs.clone();
            let failures = function.failures.clone();
            (self.call(target, arguments, call.span)?, outputs, failures)
        } else if let ast::ExpressionKind::Call(target, arguments) = &call.kind
            && let Some(
                name @ ("wait" | "stop" | "timeout" | "race" | "run" | "parallel" | "blocking"),
            ) = target.path().as_deref()
        {
            let checked = self.task(name, arguments, call.span, false)?;
            let ExpressionKind::Builtin(Builtin::Task(op), arguments) = &checked.kind else {
                unreachable!()
            };
            let targets = op.targets(arguments);
            let failures = targets
                .iter()
                .flat_map(|target| &self.functions[*target].as_ref().unwrap().failures)
                .copied()
                .collect::<BTreeSet<_>>();
            let unknown = targets
                .iter()
                .any(|target| self.functions[*target].as_ref().unwrap().unknown_failures);
            if failures.is_empty() && !unknown {
                return Err(Diagnostic::new(
                    "C012",
                    "result on an infallible call is redundant",
                    span,
                ));
            }
            let outputs = op.output_target().map_or_else(Vec::new, |target| {
                self.functions[target]
                    .as_ref()
                    .unwrap()
                    .signature
                    .outputs
                    .clone()
            });
            (checked, outputs, failures)
        } else if matches!(&call.kind, ast::ExpressionKind::Call(target, _) if target.path().as_deref() == Some("dever.json.decode"))
        {
            let [field] = variant.fields.as_slice() else {
                return Err(Diagnostic::new(
                    "C005",
                    "JSON decode capture requires one typed success field",
                    span,
                ));
            };
            if field.range.is_some() {
                return Err(Diagnostic::new(
                    "C008",
                    "JSON decode capture cannot invent a scalar range; declare constrained record fields",
                    span,
                ));
            }
            let checked = self.decode_json(arguments, Some(&field.kind), call.span, false)?;
            let ExpressionKind::Builtin(Builtin::Json(JsonOp::Decode(error)), _) = checked.kind
            else {
                unreachable!()
            };
            (
                checked,
                vec![field.clone()],
                BTreeSet::from([Failure::Choice(error, 1)]),
            )
        } else if let ast::ExpressionKind::Call(target, arguments) = &call.kind
            && let Some(name) = target.path()
            && let Some(checked) = self.database(&name, arguments, call.span, false)?
        {
            let ExpressionKind::Builtin(
                Builtin::Database { error, .. }
                | Builtin::Enqueue { error, .. }
                | Builtin::JobStates { error, .. },
                _,
            ) = checked.kind
            else {
                unreachable!()
            };
            let outputs = vec![Field {
                model: None,
                name: "value".into(),
                kind: checked.value_type.clone(),
                range: None,
                private: false,
                span: call.span,
            }];
            (
                checked,
                outputs,
                (0..10)
                    .map(|variant| Failure::Choice(error, variant))
                    .collect(),
            )
        } else {
            return Err(Diagnostic::new(
                "C005",
                "result requires a fallible function call",
                span,
            ));
        };
        if variant.fields.len() != outputs.len()
            || variant.fields.iter().zip(&outputs).any(|(wanted, actual)| {
                wanted.kind != actual.kind
                    || wanted.range.is_some_and(|required| {
                        !actual
                            .guaranteed_range()
                            .is_some_and(|range| required.contains(range))
                    })
            })
        {
            return Err(Diagnostic::new(
                "C005",
                "result success fields must accept the declared call outputs",
                span,
            ));
        }
        let errors = capture_errors(
            variants,
            &failures,
            *definition,
            &self.types.definitions,
            span,
        )?;
        let success = *success;
        let call = checked;
        Ok(Self::node(
            ExpressionKind::Capture(Box::new(Capture {
                call,
                definition: *definition,
                success,
                errors,
            })),
            Type::Named(*definition),
            span,
        ))
    }
}

fn capture_errors(
    variants: &[Variant],
    failures: &BTreeSet<Failure>,
    definition: usize,
    definitions: &[Definition],
    span: Span,
) -> Result<Vec<(Failure, usize, bool)>, Diagnostic> {
    let mut errors = Vec::new();
    for failure in failures {
        let targets = variants
            .iter()
            .enumerate()
            .filter(|(_, variant)| variant.error)
            .filter_map(|(index, variant)| {
                if matches!(failure, Failure::Api(_))
                    && let [field] = variant.fields.as_slice()
                    && let Type::Named(origin) = field.kind
                    && definitions[origin].name == "dever.api.app.Error"
                {
                    return Some((index, true));
                }
                if *failure == Failure::Choice(definition, index) {
                    return Some((index, false));
                }
                if let (Failure::Choice(origin, _), [field]) = (failure, variant.fields.as_slice())
                    && field.kind == Type::Named(*origin)
                {
                    return Some((index, true));
                }
                None
            })
            .collect::<Vec<_>>();
        let [(index, wrapped)] = targets.as_slice() else {
            return Err(Diagnostic::new(
                "C005",
                "result requires one nominally matching branch for each error",
                span,
            ));
        };
        errors.push((*failure, *index, *wrapped));
    }
    Ok(errors)
}
