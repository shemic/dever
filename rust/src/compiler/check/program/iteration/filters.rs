//! 过滤条件建立本行的类型事实与绑定，其他行从原环境重新检查。
use super::*;
use crate::compiler::check::rules;

pub(super) fn check<'a>(
    checker: &mut Checker<'_>,
    fields: &[Field],
    conditions: impl Iterator<Item = (&'a ast::Condition, &'a Expression)>,
) -> Result<(Vec<LoopFilter>, HashSet<String>), Diagnostic> {
    let mut filters = Vec::new();
    let mut bound = checker.names.keys().cloned().collect::<HashSet<_>>();
    bound.extend(fields.iter().map(|field| field.name.clone()));
    for (condition, value) in conditions {
        if condition
            .alternatives
            .iter()
            .any(|pattern| matches!(pattern, ast::Pattern::Other))
        {
            return Err(Diagnostic::new(
                "C005",
                "loop filters do not have an other complement",
                condition.span,
            ));
        }
        let condition =
            rules::resolve_condition(condition, &value.value_type, checker.types, &mut bound)?;
        // '-' 不求值列头；同格有任意条件时其他候选也不增加计算。
        if !condition
            .alternatives
            .iter()
            .any(|pattern| matches!(pattern, Pattern::Any))
        {
            let mut present = None;
            let mut input_fact = None;
            if let ExpressionKind::Variable(input) = value.kind {
                let mut local = checker.names[&checker.locals[input].name];
                let mut field = checker.locals[local].clone();
                field.range = checker.ranges.get(&local).copied().or(field.range);
                let fact = rules::filter_fact(&field, &condition, checker.types)?;
                input_fact = Some(fact.clone());
                if fact.present
                    && let Type::Optional(inner) = &checker.locals[local].kind
                {
                    let source = local;
                    local = checker.bind(
                        field.name,
                        inner.as_ref().clone(),
                        fact.range,
                        fact.boolean,
                        condition.span,
                    );
                    present = Some(PresentInput {
                        input: source,
                        local,
                    });
                }
                if let Some(range) = fact.range {
                    checker.ranges.insert(local, range);
                }
                if let Some(value) = fact.boolean {
                    checker.bools.insert(local, value);
                }
                if let Some(variants) = fact.variants {
                    checker.variants.insert(local, variants);
                }
            }
            let has_bindings = matches!(&condition.alternatives[0], Pattern::Variant(_, names) if !names.is_empty());
            let (binding_source, temporary, bindings) = if has_bindings {
                let (source, temporary) = if let ExpressionKind::Variable(local) = value.kind {
                    (local, false)
                } else {
                    let local = checker.locals.len();
                    checker.locals.push(Field {
                        model: None,
                        name: String::new(),
                        kind: value.value_type.clone(),
                        range: value.range,
                        private: false,
                        span: value.span,
                    });
                    (local, true)
                };
                (
                    Some(source),
                    temporary,
                    super::super::rule::bind_payloads(checker, source, &condition),
                )
            } else {
                (None, false, Vec::new())
            };
            filters.push(LoopFilter {
                value: value.clone(),
                condition,
                fact: input_fact,
                present,
                binding_source,
                temporary,
                bindings,
            });
        }
    }
    Ok((filters, bound))
}
