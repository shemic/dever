//! 入口绑定统一复用目标、wire 和事务合同，HTTP 仅增加协议与访问约束。
use super::*;
use crate::syntax::source::Span;
pub(super) mod rest;

pub(super) fn command(
    declaration: &ast::Declaration,
    modules: &[Module],
    calls: &calls::Calls<'_>,
    functions: &[Option<Function>],
    types: &Types<'_>,
    names: &HashMap<String, usize>,
) -> Result<Command, Diagnostic> {
    let ast::Declaration::Command {
        name,
        target,
        span,
        long,
    } = declaration
    else {
        unreachable!()
    };
    let span = *span;
    let module = &modules[span.source];
    if module.role != Role::Api && !module.standalone {
        return Err(Diagnostic::new(
            "C003",
            "command bindings belong in API files",
            span,
        ));
    }
    let identity = format!("{}.{}.{name}", module.component, module.domain);
    if names[&identity] > 1 {
        return Err(Diagnostic::new("C001", "duplicate command", span));
    }
    let (function, checked) = target_function(target, module, span, modules, calls, functions)?;
    if checked.effects.identity || checked.effects.session || checked.effects.request {
        return Err(Diagnostic::new(
            "C013",
            "CMD cannot read an HTTP identity or request context",
            span,
        ));
    }
    crate::compiler::check::wire::signature(&checked.signature, &types.definitions, span, false)?;
    transaction(function, *long, checked, functions, span)?;
    let mut components = BTreeSet::new();
    if checked.effects.database {
        reachable_expression(function, functions, calls, |value| {
            if let Some(models) = auth::tenant_models(value, &types.definitions) {
                for index in models {
                    let source = types.definitions[index].span.unwrap().source;
                    components.insert(&modules[source].component);
                }
            } else if let ExpressionKind::Builtin(Builtin::Enqueue { job, .. }, _) = &value.kind {
                components.insert(&modules[types.jobs[*job].span.source].component);
            }
            false
        });
    }
    let tenant_components = (!components.is_empty()).then(|| {
        components.insert(&module.component);
        components.into_iter().cloned().collect()
    });
    Ok(Command {
        tenant_components,
        long: *long,
        name: identity,
        function,
        span,
    })
}

fn target_function<'f>(
    target: &str,
    module: &Module,
    span: Span,
    modules: &[Module],
    calls: &calls::Calls<'_>,
    functions: &'f [Option<Function>],
) -> Result<(usize, &'f Function), Diagnostic> {
    let reference = module.reference(target);
    let &function = calls
        .by_name
        .get(&reference)
        .ok_or_else(|| Diagnostic::new("C004", "unknown entry target", span))?;
    if function >= calls.concrete {
        return Err(Diagnostic::new(
            "C005",
            "entry target cannot require static handler parameters",
            span,
        ));
    }
    let target_module = &modules[calls.functions[function].span.source];
    if !module.same_domain(target_module) || target_module.role != Role::App {
        return Err(Diagnostic::new(
            "C003",
            "entry target must be an App in the same domain",
            span,
        ));
    }
    let checked = functions[function]
        .as_ref()
        .ok_or_else(|| Diagnostic::new("C004", "entry depends on an invalid definition", span))?;
    Ok((function, checked))
}
fn transaction(
    function: usize,
    long: bool,
    checked: &Function,
    functions: &[Option<Function>],
    span: Span,
) -> Result<(), Diagnostic> {
    if checked.effects.database_write && !long && !checked.effects.transaction_safe() {
        return Err(Diagnostic::new(
            "C013",
            "ordinary writing entry is transactional; external effects require a long entry and explicit transaction flows",
            span,
        ));
    }
    if long {
        crate::compiler::check::effects::long_entry(function, functions, span)?;
    }
    Ok(())
}

pub(super) fn http(
    declarations: &[ast::Declaration],
    modules: &[Module],
    calls: &calls::Calls<'_>,
    functions: &[Option<Function>],
    definitions: &[Definition],
) -> (Vec<HttpEntry>, Vec<Diagnostic>) {
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashMap::new();
    for declaration in declarations {
        let ast::Declaration::Http(entry) = declaration else {
            continue;
        };
        let result = (|| {
            let span = entry.span;
            let module = &modules[span.source];
            if module.role != Role::Api {
                return Err(Diagnostic::new(
                    "C003",
                    "HTTP bindings belong in API files",
                    span,
                ));
            }
            let (function, checked) =
                target_function(&entry.target, module, span, modules, calls, functions)?;
            crate::compiler::check::wire::signature(&checked.signature, definitions, span, true)?;
            if checked
                .signature
                .inputs
                .iter()
                .any(|f| f.kind == Type::Upload)
            {
                if entry.method != "post" {
                    return Err(Diagnostic::new(
                        "C014",
                        "Upload requires a POST multipart entry",
                        span,
                    ));
                }
                for field in checked
                    .signature
                    .inputs
                    .iter()
                    .filter(|f| f.kind != Type::Upload)
                {
                    let kind = match &field.kind {
                        Type::Optional(inner) => inner.as_ref(),
                        kind => kind,
                    };
                    if matches!(kind, Type::List(_) | Type::Json)
                        || matches!(kind,Type::Named(i) if matches!(definitions[*i].shape,Shape::Record(_)))
                    {
                        return Err(Diagnostic::new(
                            "C005",
                            "multipart fields must be scalar",
                            field.span,
                        ));
                    }
                }
            }
            if checked.effects.session && entry.method == "get" {
                return Err(Diagnostic::new(
                    "C014",
                    "session issuance and Cookie changes require an HTTP write entry",
                    span,
                ));
            }
            if checked.effects.authorization_write
                && (entry.access != HttpAccess::Protected || entry.long || entry.method == "get")
            {
                return Err(Diagnostic::new(
                    "C014",
                    "authorization changes require an ordinary protected HTTP write entry",
                    span,
                ));
            }
            if entry.access == HttpAccess::Public && checked.effects.identity {
                return Err(Diagnostic::new(
                    "C013",
                    "public HTTP cannot read a verified identity",
                    span,
                ));
            }
            if checked.effects.blocking || checked.effects.output {
                return Err(Diagnostic::new(
                    "C013",
                    "HTTP handlers cannot block the executor or write stdout; use explicit blocking for synchronous I/O",
                    span,
                ));
            }
            transaction(function, entry.long, checked, functions, span)?;
            if entry.method == "get" && (entry.long || checked.effects.database_write) {
                return Err(Diagnostic::new(
                    "C013",
                    "GET cannot be long, write a Model or enqueue a Job",
                    span,
                ));
            }
            if matches!(entry.method.as_str(), "get" | "delete") {
                for field in &checked.signature.inputs {
                    let kind = match &field.kind {
                        Type::Optional(inner) => inner,
                        kind => kind,
                    };
                    if !matches!(
                        kind,
                        Type::Bool
                            | Type::Int
                            | Type::Float
                            | Type::Decimal
                            | Type::Text
                            | Type::Uuid
                            | Type::Id
                            | Type::ModelId(_)
                            | Type::DateTime
                            | Type::Date
                            | Type::Time
                            | Type::Duration
                    ) && !matches!(kind, Type::Named(i) if matches!(definitions[*i].shape, Shape::Choice(_)))
                    {
                        return Err(Diagnostic::new(
                            "C005",
                            "HTTP query inputs must be scalar",
                            field.span,
                        ));
                    }
                }
            }
            let mut tenant_model = None;
            if entry.access != HttpAccess::Protected {
                let public_database =
                    entry.access == HttpAccess::Public && checked.effects.database;
                if let Some(site) = reachable_expression(function, functions, calls, |value| {
                    if public_database
                        && tenant_model.is_none()
                        && auth::uses_tenant_model(value, definitions)
                    {
                        tenant_model = Some(value.span);
                    }
                    matches!(
                        value.kind,
                        ExpressionKind::Builtin(Builtin::Enqueue { .. }, _)
                    ) || (entry.access == HttpAccess::Public
                        && matches!(
                            value.kind,
                            ExpressionKind::Builtin(Builtin::JobStates { .. }, _)
                        ))
                }) {
                    return Err(Diagnostic::new(
                        "C014",
                        "HTTP entry cannot access this Job queue with its declared identity",
                        site,
                    ));
                }
            }
            let topic = module.topic.as_deref().unwrap_or("").replace('.', "/");
            let path = format!(
                "/{}/{}/{}{}",
                module.component,
                module.domain,
                if topic.is_empty() {
                    String::new()
                } else {
                    format!("{topic}/")
                },
                entry.name
            );
            let method = entry.method.to_ascii_uppercase();
            if let Some(previous) = seen.insert((method.clone(), path.clone()), span) {
                let mut error = Diagnostic::new("C001", "duplicate HTTP method and path", span);
                error.related.push((previous, "previous entry".into()));
                return Err(error);
            }
            Ok(HttpEntry {
                rest: None,
                tenant_model,
                access: entry.access,
                long: entry.long,
                method,
                path,
                topic,
                component: module.component.clone(),
                domain: module.domain.clone(),
                action: entry.name.clone(),
                function,
                span,
            })
        })();
        match result {
            Ok(entry) => entries.push(entry),
            Err(error) => errors.push(error),
        }
    }
    (entries, errors)
}
