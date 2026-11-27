//! 领域依赖统一包含调用、签名和构造类型；互不递归的函数也不能组成领域环。

use super::calls;
use crate::compiler::{model::*, project::Module};
use crate::syntax::{diagnostic::Diagnostic, source::Span};
use std::collections::{BTreeMap, HashMap};

pub(super) fn analyze(
    definitions: &[Definition],
    functions: &[Option<Function>],
    constants: &[Option<Constant>],
    settings: &[Setting],
    modules: &[Module],
    calls: &calls::Calls<'_>,
) -> (std::collections::HashSet<usize>, Option<Diagnostic>) {
    let mut names = Vec::new();
    let mut domains = HashMap::new();
    let sources = modules
        .iter()
        .map(|module| {
            let name = format!("{}.{}", module.component, module.domain);
            *domains.entry(name.clone()).or_insert_with(|| {
                let index = names.len();
                names.push(name);
                index
            })
        })
        .collect::<Vec<_>>();
    let mut edges = vec![BTreeMap::new(); names.len()];
    let mut add = |source: usize, target: usize, span: Span| {
        if sources[source] != sources[target] {
            edges[sources[source]]
                .entry(sources[target])
                .or_insert(span);
        }
    };
    for call in &calls.edges {
        if !call.through_handler {
            add(
                call.span.source,
                calls.functions[call.target].span.source,
                call.span,
            );
        }
    }
    for bindings in &calls.contracts {
        for binding in bindings.iter().filter(|binding| !binding.forwarded) {
            add(
                binding.span.source,
                calls.functions[binding.target].span.source,
                binding.span,
            );
        }
    }
    for definition in definitions {
        if definition.span.is_none() {
            continue;
        }
        let fields = match &definition.shape {
            Shape::Record(fields) => fields.iter().collect::<Vec<_>>(),
            Shape::Choice(variants) => variants
                .iter()
                .flat_map(|variant| &variant.fields)
                .collect(),
        };
        for field in fields {
            types(&field.kind, field.span, definitions, &mut add);
        }
    }
    for setting in settings {
        types(
            &setting.field.kind,
            setting.field.span,
            definitions,
            &mut add,
        );
    }
    for function in functions.iter().flatten() {
        for (target, span) in &function.setting_references {
            add(span.source, settings[*target].field.span.source, *span);
        }
        for (target, span) in &function.constant_references {
            add(
                span.source,
                constants[*target]
                    .as_ref()
                    .expect("checked constant")
                    .span
                    .source,
                *span,
            );
        }
        for field in function
            .signature
            .inputs
            .iter()
            .chain(&function.signature.outputs)
            .chain(&function.locals)
        {
            types(&field.kind, field.span, definitions, &mut add);
        }
        let mut expressions = Vec::new();
        match &function.body {
            Body::Contract => {}
            Body::Dispatch(dispatch) => {
                expressions.extend(dispatch.variants.iter().map(|v| &v.call))
            }
            Body::Statements { statements, .. } => {
                for statement in statements {
                    match statement {
                        Statement::Assign { value, .. } | Statement::Action(value) => {
                            expressions.push(value)
                        }
                        Statement::Check { condition, error } => {
                            expressions.extend([condition, error])
                        }
                        Statement::NonNull { value, error, .. } => {
                            expressions.extend([value, error])
                        }
                    }
                }
            }
            Body::Rule(rows) => expressions.extend(rows.iter().flat_map(|row| &row.results)),
            Body::Loop(iteration) => expressions.extend(iteration.expressions()),
        }
        while let Some(expression) = expressions.pop() {
            types(
                &expression.value_type,
                expression.span,
                definitions,
                &mut add,
            );
            use ExpressionKind::*;
            match &expression.kind {
                Call(_, arguments) => expressions.extend(arguments),
                Field(value, _)
                | Some(value)
                | Unary(_, value)
                | DecimalFromInt(value)
                | Fail(value) => expressions.push(value),
                Binary(_, left, right) | UpdateField(left, _, right) => {
                    expressions.extend([left.as_ref(), right.as_ref()])
                }
                Builtin(_, values) | List(values) | Variant(_, _, values) => {
                    expressions.extend(values)
                }
                Record(_, fields) => expressions.extend(fields.iter().map(|(_, value)| value)),
                Map {
                    entries: values, ..
                } => {
                    for (key, value) in values {
                        expressions.extend([key, value]);
                    }
                }
                Capture(capture) => expressions.push(&capture.call),
                _ => {}
            }
        }
    }
    for constant in constants.iter().flatten() {
        for (target, span) in &constant.references {
            add(
                span.source,
                constants[*target]
                    .as_ref()
                    .expect("checked constant")
                    .span
                    .source,
                *span,
            );
        }
        types(
            &constant.value.value_type,
            constant.span,
            definitions,
            &mut add,
        );
    }
    let edges = edges
        .into_iter()
        .map(|edges| edges.into_iter().collect())
        .collect::<Vec<_>>();
    let (order, error) = calls::partial_order(
        &edges,
        &names,
        "cyclic domain dependencies through calls or types",
    );
    let mut blocked = vec![true; names.len()];
    for domain in order {
        blocked[domain] = false;
    }
    let excluded = sources
        .iter()
        .enumerate()
        .filter_map(|(source, domain)| blocked[*domain].then_some(source))
        .collect();
    (excluded, error)
}

fn types(
    kind: &Type,
    span: Span,
    definitions: &[Definition],
    add: &mut impl FnMut(usize, usize, Span),
) {
    let mut pending = vec![kind];
    while let Some(kind) = pending.pop() {
        match kind {
            Type::ModelId(source) => add(span.source, *source, span),
            Type::Named(index) => {
                if let Some(origin) = definitions[*index].span {
                    add(span.source, origin.source, span);
                } else if let Shape::Choice(variants) = &definitions[*index].shape {
                    pending.extend(
                        variants
                            .iter()
                            .flat_map(|variant| variant.fields.iter().map(|field| &field.kind)),
                    );
                }
            }
            Type::Optional(inner)
            | Type::List(inner)
            | Type::Channel(inner)
            | Type::AsyncStream(inner)
            | Type::Stream(inner) => pending.push(inner),
            Type::Map(key, value) | Type::MapEntry(key, value) => {
                pending.extend([key.as_ref(), value.as_ref()])
            }
            _ => {}
        }
    }
}
