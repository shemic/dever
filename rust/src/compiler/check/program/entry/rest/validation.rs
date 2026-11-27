//! 未绑定 REST 的字段来源也检查；验证产生的调用边不进入可执行程序。
use super::*;

pub(super) fn unused(
    types: &Types<'_>,
    calls: &mut calls::Calls<'_>,
    constants: &constants::Constants<'_>,
    functions: &[Option<Function>],
    http: &[HttpEntry],
) -> Vec<Diagnostic> {
    let used = http
        .iter()
        .filter_map(|e| e.rest.as_ref().map(|r| r.record))
        .collect::<BTreeSet<_>>();
    let mut errors = Vec::new();
    for (index, definition) in types.definitions.iter().enumerate() {
        if definition.model.is_none() || used.contains(&index) {
            continue;
        }
        let fields = definition.columns();
        if let Err(error) = bindings::validate(fields, false) {
            errors.push(error);
            continue;
        }
        for field in fields.iter().skip(2) {
            let model = field.model.as_ref().unwrap();
            for source in [&model.create, &model.replace, &model.search]
                .into_iter()
                .flatten()
            {
                let first = calls.edges.len();
                let checked = (|| {
                    bindings::bind(source, functions.len(), types, calls, functions)?;
                    let mut input = field.clone();
                    input.name = "input".into();
                    input.range = None;
                    input.model = None;
                    let mut checker = Checker {
                        constants,
                        constant_references: Vec::new(),
                        test_settings: false,
                        setting_references: Vec::new(),
                        allow_settings: false,
                        caller: functions.len(),
                        unknown_failures: false,
                        types,
                        calls,
                        functions,
                        locals: vec![input],
                        names: [("input".into(), 0)].into(),
                        ranges: HashMap::new(),
                        bools: HashMap::new(),
                        variants: HashMap::new(),
                        failures: BTreeSet::new(),
                        contracts: HashMap::new(),
                    };
                    expression(&mut checker, source, &field.kind).map(|_| ())
                })();
                calls.edges.truncate(first);
                calls.by_span.retain(|_, edge| *edge < first);
                if let Err(error) = checked {
                    errors.push(error);
                }
            }
        }
    }
    errors
}

pub(super) fn expression(
    checker: &mut Checker<'_>,
    source: &ast::Expression,
    kind: &Type,
) -> Result<Expression, Diagnostic> {
    let value = checker.expression(source, Some(kind))?;
    let mut effects = value.effects(checker.functions);
    effects.identity = false;
    effects.request = effects.response_headers;
    if !effects.pure() {
        return Err(Diagnostic::new(
            "C014",
            "REST fields permit only values, trusted identity and read-only request metadata",
            source.span,
        ));
    }
    Ok(value)
}
