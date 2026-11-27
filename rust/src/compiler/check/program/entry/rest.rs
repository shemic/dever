//! REST 展开成普通具体函数；查询、写入、归属过滤复用 Model 检查器。
use super::*;
mod bindings;
mod operation;
mod validation;

pub(in crate::compiler::check::program) fn build(
    declarations: &[ast::Declaration],
    types: &Types<'_>,
    calls: &mut calls::Calls<'_>,
    constants: &constants::Constants<'_>,
    functions: &[Option<Function>],
    http: &mut Vec<HttpEntry>,
) -> (Vec<Function>, Vec<Diagnostic>) {
    let mut result = Vec::new();
    let mut errors = Vec::new();
    for declaration in declarations {
        let ast::Declaration::Rest { model, span } = declaration else {
            continue;
        };
        let edge_start = calls.edges.len();
        let checked = (|| {
            let module = types.module(span.source);
            if module.role != Role::Api {
                return Err(Diagnostic::new(
                    "C003",
                    "REST belongs in an API file",
                    *span,
                ));
            }
            let claims = types.named("dever.auth.Claims", span.source);
            if !claims.is_some_and(|claims| {
                functions.iter().flatten().any(|f| {
                    types.module(f.signature.span.source).role == Role::App
                        && f.signature.inputs.len() == 1
                        && f.signature.inputs[0].kind == Type::Named(claims)
                })
            }) {
                return Err(Diagnostic::new(
                    "C014",
                    "REST requires a compiled App verify function",
                    *span,
                ));
            }
            let identity = if model == "data" {
                module
                    .reference("data.id")
                    .trim_end_matches(".id")
                    .to_owned()
            } else {
                module.reference(model)
            };
            let (source, record_name) = types.models.get(&identity).ok_or_else(|| {
                Diagnostic::new("C014", "REST requires a same-domain Model", *span)
            })?;
            if !module.same_domain(types.module(*source)) {
                return Err(Diagnostic::new(
                    "C014",
                    "REST requires a same-domain Model",
                    *span,
                ));
            }
            let record = types.named(record_name, span.source).unwrap();
            let fields = types.definitions[record].columns();
            if fields.len() < 2 {
                return Err(Diagnostic::new(
                    "C014",
                    "REST depends on an invalid Model",
                    *span,
                ));
            }
            bindings::validate(fields, true)?;
            let owners = fields
                .iter()
                .enumerate()
                .filter_map(|(i, f)| f.model.as_ref().and_then(|m| m.owner).map(|user| (i, user)))
                .collect::<Vec<_>>();
            if owners.len() > 1 {
                return Err(Diagnostic::new(
                    "C014",
                    "REST permits one owner field",
                    *span,
                ));
            }
            let owner = owners.first().copied();
            for field in fields.iter().filter(|f| !f.private) {
                crate::compiler::check::wire::collect_types(
                    &field.kind,
                    &types.definitions,
                    field.span,
                    &mut BTreeSet::new(),
                )?;
            }
            let topic = module.topic.as_deref().unwrap_or("").replace('.', "/");
            let path = format!(
                "/{}/{}{}",
                module.component,
                module.domain,
                if topic.is_empty() {
                    String::new()
                } else {
                    format!("/{topic}")
                }
            );
            if http.iter().any(|e| {
                e.path == path
                    || e.path.starts_with(&format!("{path}/"))
                    || (e.rest.is_some() && path.starts_with(&format!("{}/", e.path)))
            }) {
                return Err(Diagnostic::new(
                    "C001",
                    "REST route overlaps an existing HTTP route",
                    *span,
                ));
            }
            let mut entries = Vec::new();
            let mut generated = Vec::new();
            for (method, action, detail) in [
                ("GET", "read", false),
                ("GET", "read", true),
                ("POST", "create", false),
                ("PUT", "replace", true),
                ("DELETE", "delete", true),
            ] {
                let mut entry = HttpEntry {
                    rest: Some(RestEntry {
                        search: None,
                        record,
                        detail,
                        owner,
                    }),
                    tenant_model: None,
                    access: HttpAccess::Protected,
                    long: false,
                    method: method.into(),
                    action: action.into(),
                    path: path.clone(),
                    topic: topic.clone(),
                    component: module.component.clone(),
                    domain: module.domain.clone(),
                    function: functions.len() + result.len() + generated.len(),
                    span: *span,
                };
                for field in fields.iter().skip(2) {
                    let model = field.model.as_ref().unwrap();
                    let value = match method {
                        "POST" => model.create.as_ref(),
                        "PUT" => model.replace.as_ref(),
                        _ => None,
                    };
                    if let Some(value) = value {
                        bindings::bind(value, entry.function, types, calls, functions)?;
                    }
                }
                let search = if method == "GET" && !detail {
                    fields
                        .iter()
                        .position(|f| f.model.as_ref().is_some_and(|m| m.search.is_some()))
                } else {
                    None
                };
                if let Some(field) = search {
                    entry.rest.as_mut().unwrap().search = Some((field, entry.function + 1));
                }
                generated.push(operation::function(
                    &entry, &identity, types, calls, constants, functions, false,
                )?);
                if let Some(field) = search {
                    let mut helper = entry.clone();
                    helper.function += 1;
                    bindings::bind(
                        fields[field]
                            .model
                            .as_ref()
                            .unwrap()
                            .search
                            .as_ref()
                            .unwrap(),
                        helper.function,
                        types,
                        calls,
                        functions,
                    )?;
                    generated.push(operation::function(
                        &helper, &identity, types, calls, constants, functions, true,
                    )?);
                }
                entries.push(entry);
            }
            Ok((entries, generated))
        })();
        match checked {
            Ok((entries, generated)) => {
                http.extend(entries);
                result.extend(generated);
            }
            Err(error) => {
                calls.edges.truncate(edge_start);
                calls.by_span.retain(|_, index| *index < edge_start);
                errors.push(error);
            }
        }
    }
    errors.extend(validation::unused(types, calls, constants, functions, http));
    (result, errors)
}
