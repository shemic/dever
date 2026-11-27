//! 字段转换仅绑定真实纯函数和可信身份读取；没有运行时解释或动态调用。
use super::*;

pub(super) fn input(value: &ast::Expression) -> bool {
    let mut found = false;
    visit(value, &mut |value| {
        found |= matches!(&value.kind,ast::ExpressionKind::Name(name) if name=="input");
        Ok(())
    })
    .unwrap();
    found
}

pub(super) fn validate(fields: &[Field], rest: bool) -> Result<(), Diagnostic> {
    let mut search = false;
    for field in fields.iter().skip(2) {
        let model = field.model.as_ref().unwrap();
        for value in [&model.create, &model.replace, &model.search]
            .into_iter()
            .flatten()
        {
            if model.generated || model.owner.is_some() {
                return Err(Diagnostic::new(
                    "C014",
                    "generated and owner fields cannot have REST bindings",
                    field.span,
                ));
            }
            if field.private && input(value) {
                return Err(Diagnostic::new(
                    "C014",
                    "private REST fields cannot read client input",
                    field.span,
                ));
            }
        }
        if let Some(value) = &model.search {
            if search
                || !input(value)
                || field.private
                || !(model.index || model.unique)
                || matches!(field.kind, Type::Optional(_) | Type::Json | Type::Bytes)
                || matches!(field.name.as_str(), "page" | "size")
            {
                return Err(Diagnostic::new(
                    "C014",
                    "REST permits one indexed public scalar search field; page and size are reserved",
                    field.span,
                ));
            }
            search = true;
        }
        if rest
            && field.private
            && model.create.is_none()
            && model.default.is_none()
            && model.owner.is_none()
            && !model.generated
            && !matches!(field.kind, Type::Optional(_))
        {
            return Err(Diagnostic::new(
                "C014",
                "REST private required field needs a source",
                field.span,
            ));
        }
    }
    Ok(())
}

pub(super) fn bind(
    value: &ast::Expression,
    caller: usize,
    types: &Types<'_>,
    calls: &mut calls::Calls<'_>,
    functions: &[Option<Function>],
) -> Result<(), Diagnostic> {
    visit(value, &mut |value| {
        let ast::ExpressionKind::Call(target, _) = &value.kind else {
            return Ok(());
        };
        let Some(name) = target.path() else {
            return Err(Diagnostic::new(
                "C004",
                "REST calls must be statically named",
                target.span,
            ));
        };
        let module = types.module(target.span.source);
        let Some(&target) = calls.by_name.get(&module.reference(&name)) else {
            return Ok(());
        };
        if target >= calls.concrete {
            return Err(Diagnostic::new(
                "C014",
                "REST field calls cannot require static handler arguments",
                value.span,
            ));
        }
        let function = functions[target].as_ref().ok_or_else(|| {
            Diagnostic::new(
                "C004",
                "REST binding depends on an invalid function",
                value.span,
            )
        })?;
        let origin = types.module(function.signature.span.source);
        if !(origin.bundled_library() || module.same_domain(origin) && origin.role == Role::Domain)
        {
            return Err(Diagnostic::new(
                "C014",
                "REST fields call same-domain pure functions or standard value operations",
                value.span,
            ));
        }
        if !function.effects.pure() {
            return Err(Diagnostic::new(
                "C014",
                "REST field functions must be pure",
                value.span,
            ));
        }
        calls
            .by_span
            .insert((caller, value.span), calls.edges.len());
        calls.edges.push(Call {
            caller,
            target,
            span: value.span,
            site: value.span,
            through_handler: false,
            static_arguments: Vec::new(),
        });
        Ok(())
    })
}

fn visit(
    value: &ast::Expression,
    action: &mut impl FnMut(&ast::Expression) -> Result<(), Diagnostic>,
) -> Result<(), Diagnostic> {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        action(value)?;
        use ast::ExpressionKind::*;
        match &value.kind {
            Rule(rule) => pending.extend(
                rule.rows
                    .iter()
                    .flat_map(|row| row.results.iter().flatten()),
            ),
            Loop(l) => {
                pending.push(&l.source);
                for row in &l.rows {
                    pending.extend(
                        row.value
                            .iter()
                            .chain(row.fold.iter().map(|f| &f.seed))
                            .chain(row.guard.iter().map(|(g, _)| g)),
                    );
                }
            }
            Call(target, args) => {
                pending.push(target);
                pending.extend(args);
            }
            Field(value, _) | Unary(_, value) | Channel(_, value) => pending.push(value),
            Binary(_, a, b) => pending.extend([a.as_ref(), b.as_ref()]),
            List(items) => pending.extend(items),
            Map(items) => {
                for (key, value) in items {
                    pending.extend([key, value]);
                }
            }
            Record(_, items) => pending.extend(items.iter().map(|(_, v)| v)),
            Literal(_) | Name(_) => {}
        }
    }
    Ok(())
}
