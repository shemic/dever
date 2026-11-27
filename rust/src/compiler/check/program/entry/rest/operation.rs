// REST 共享普通表达式与 Model SQL。
use super::*;

pub(super) fn function(
    entry: &HttpEntry,
    identity: &str,
    types: &Types<'_>,
    calls: &calls::Calls<'_>,
    constants: &constants::Constants<'_>,
    functions: &[Option<Function>],
    filtered: bool,
) -> Result<Function, Diagnostic> {
    let rest = entry.rest.as_ref().unwrap();
    let span = entry.span;
    let fields = types.definitions[rest.record].columns();
    let field = |name: &str, kind| Field {
        name: name.into(),
        kind,
        span,
        model: None,
        range: None,
        private: false,
    };
    let mut inputs = Vec::new();
    if rest.detail {
        inputs.push(field("id", fields[0].kind.clone()));
    }
    let writing = matches!(entry.method.as_str(), "POST" | "PUT" | "DELETE");
    if entry.method == "GET" && !rest.detail {
        inputs.extend([field("page", Type::Int), field("size", Type::Int)]);
    }
    if filtered {
        let mut field = fields[rest.search.unwrap().0].clone();
        field.range = None;
        inputs.push(field);
    }
    if matches!(entry.method.as_str(), "POST" | "PUT") {
        inputs.extend(
            fields
                .iter()
                .skip(2)
                .filter(|f| {
                    let m = f.model.as_ref().unwrap();
                    let binding = if entry.method == "POST" {
                        &m.create
                    } else {
                        &m.replace
                    };
                    !f.private
                        && binding.as_ref().is_none_or(bindings::input)
                        && !f
                            .model
                            .as_ref()
                            .is_some_and(|m| m.generated || m.owner.is_some())
                })
                .cloned()
                .map(|mut f| {
                    f.range = None;
                    f
                }),
        );
    }
    let mut checker = Checker {
        constants,
        constant_references: Vec::new(),
        test_settings: false,
        setting_references: Vec::new(),
        allow_settings: false,
        caller: entry.function,
        unknown_failures: false,
        types,
        calls,
        functions,
        locals: inputs.clone(),
        names: inputs
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.clone(), i))
            .collect(),
        ranges: HashMap::new(),
        bools: HashMap::new(),
        variants: HashMap::new(),
        failures: BTreeSet::new(),
        contracts: HashMap::new(),
    };
    let (mut statements, value, extra_effects, empty_update) =
        query(&mut checker, entry, rest, identity, &inputs, filtered)?;
    let kind = if rest.detail && (entry.method == "GET" || empty_update) {
        Type::Named(rest.record)
    } else {
        value.value_type.clone()
    };
    let output = checker.bind("rest_result".into(), kind.clone(), None, None, span);
    if rest.detail && (entry.method == "GET" || empty_update) {
        required(
            &mut checker,
            &mut statements,
            value,
            output,
            node(
                span,
                ExpressionKind::ApiError(ApiError::NotFound),
                Type::ApiError,
            ),
        );
        checker.failures.insert(Failure::Api(ApiError::NotFound));
    } else {
        statements.push(Statement::Assign {
            local: output,
            value,
        });
    }
    let outputs = if entry.method == "DELETE" {
        statements.push(Statement::Check {
            condition: node(
                span,
                ExpressionKind::Binary(
                    Binary::Greater,
                    Box::new(checker.variable(output, span)),
                    Box::new(node(
                        span,
                        ExpressionKind::Number(numeric::Number::Int(0)),
                        Type::Int,
                    )),
                ),
                Type::Bool,
            ),
            error: node(
                span,
                ExpressionKind::ApiError(ApiError::NotFound),
                Type::ApiError,
            ),
        });
        checker.failures.insert(Failure::Api(ApiError::NotFound));
        Vec::new()
    } else {
        vec![output]
    };
    let function_name = format!(
        "{}.rest{}{}",
        types.module(span.source).identity(),
        entry.method,
        if rest.detail {
            "Detail"
        } else if filtered {
            "Search"
        } else {
            "Collection"
        }
    );
    let signature = Signature {
        name: function_name.clone(),
        source_name: function_name.clone(),
        label: function_name,
        inputs,
        outputs: outputs
            .iter()
            .map(|_| field("value", kind.clone()))
            .collect(),
        span,
    };
    let body = Body::Statements {
        statements,
        outputs,
        flow: None,
    };
    let failure_summary = crate::compiler::check::failure::check(
        &signature,
        &checker.locals,
        &body,
        false,
        &types.definitions,
        functions,
        &types.error_types,
    )?;
    Ok(Function {
        test_trace: false,
        transaction: false,
        effects: Effects {
            request: extra_effects.request,
            identity: rest.owner.is_some() || extra_effects.identity,
            database: true,
            database_write: writing,
            suspends: true,
            ..Effects::default()
        },
        setting_references: Vec::new(),
        uses_settings: false,
        adapter_setting: None,
        constant_references: checker.constant_references,
        signature,
        locals: checker.locals,
        body,
        failures: checker.failures,
        failure_summary,
        unknown_failures: false,
    })
}

fn query(
    checker: &mut Checker<'_>,
    entry: &HttpEntry,
    rest: &RestEntry,
    identity: &str,
    inputs: &[Field],
    filtered: bool,
) -> Result<(Vec<Statement>, Expression, Effects, bool), Diagnostic> {
    let span = entry.span;
    let types = checker.types;
    let fields = types.definitions[rest.record].columns();
    let functions = checker.functions;
    let name = |name: &str| ast::Expression {
        kind: ast::ExpressionKind::Name(name.into()),
        span,
        depth: 0,
    };
    let block = |items: Vec<(&str, ast::Expression)>| ast::Expression {
        kind: ast::ExpressionKind::Map(
            items
                .into_iter()
                .map(|(key, value)| (name(key), value))
                .collect(),
        ),
        span,
        depth: 1,
    };
    let binary = |op: &str, a, b| ast::Expression {
        kind: ast::ExpressionKind::Binary(op.into(), Box::new(a), Box::new(b)),
        span,
        depth: 1,
    };
    let mut statements = Vec::new();
    let mut filter = if rest.detail {
        Some(binary("==", name("id"), name("id")))
    } else {
        None
    };
    if let Some((position, user)) = rest.owner {
        let Type::ModelId(source) = fields[position].kind else {
            unreachable!()
        };
        let local = checker.bind(
            "#rest_owner".into(),
            fields[position].kind.clone(),
            None,
            None,
            span,
        );
        required(
            checker,
            &mut statements,
            node(
                span,
                ExpressionKind::Builtin(
                    Builtin::Identity(if user {
                        IdentityOp::User(source)
                    } else {
                        IdentityOp::Tenant(source)
                    }),
                    vec![],
                ),
                Type::Optional(Box::new(fields[position].kind.clone())),
            ),
            local,
            node(
                span,
                ExpressionKind::ApiError(ApiError::Forbidden),
                Type::ApiError,
            ),
        );
        checker.failures.insert(Failure::Api(ApiError::Forbidden));
        let condition = binary("==", name(&fields[position].name), name("#rest_owner"));
        filter = Some(match filter {
            Some(previous) => binary("and", previous, condition),
            None => condition,
        });
    }
    let mut write_values = Vec::new();
    let mut extra_effects = Effects::default();
    let mut search_local = None;
    if filtered {
        let position = rest.search.unwrap().0;
        let field = &fields[position];
        let binding = field.model.as_ref().unwrap().search.as_ref().unwrap();
        let names = std::mem::take(&mut checker.names);
        checker.names.insert("input".into(), 2);
        let value = validation::expression(checker, binding, &field.kind)?;
        checker.names = names;
        let effects = value.effects(functions);
        extra_effects.include(effects);
        let local = checker.bind(
            "#rest_search".into(),
            field.kind.clone(),
            None,
            None,
            binding.span,
        );
        statements.push(Statement::Assign { local, value });
        let condition = binary("==", name(&field.name), name("#rest_search"));
        filter = Some(match filter {
            Some(previous) => binary("and", previous, condition),
            None => condition,
        });
        search_local = Some((position, local));
    }
    if matches!(entry.method.as_str(), "POST" | "PUT") {
        for (position, field) in fields.iter().enumerate().skip(2) {
            let model = field.model.as_ref().unwrap();
            if model.generated || model.owner.is_some() {
                continue;
            }
            let binding = if entry.method == "POST" {
                &model.create
            } else {
                &model.replace
            };
            if let Some(binding) = binding {
                let names = std::mem::take(&mut checker.names);
                if bindings::input(binding) {
                    checker.names.insert(
                        "input".into(),
                        inputs.iter().position(|f| f.name == field.name).unwrap(),
                    );
                }
                let value = validation::expression(checker, binding, &field.kind)?;
                checker.names = names;
                let effects = value.effects(functions);
                extra_effects.include(effects);
                let key = format!("#rest_field_{position}");
                let local = checker.bind(key.clone(), field.kind.clone(), None, None, binding.span);
                statements.push(Statement::Assign { local, value });
                write_values.push((field.name.as_str(), name(&key)));
            } else if !field.private {
                write_values.push((field.name.as_str(), name(&field.name)));
            }
        }
        if entry.method == "POST"
            && let Some((position, _)) = rest.owner
        {
            write_values.push((&fields[position].name, name("#rest_owner")));
        }
    }
    let mut query = Vec::new();
    if let Some(filter) = filter {
        query.push(("where", filter));
    }
    if entry.method == "GET" && !rest.detail {
        query.extend([("page", name("page")), ("size", name("size"))]);
    }
    let query = block(query);
    let empty_update = entry.method == "PUT" && write_values.is_empty();
    let (operation, arguments) = match entry.method.as_str() {
        "POST" => ("create", vec![block(write_values)]),
        "PUT" if empty_update => ("first", vec![query]),
        "PUT" => ("update", vec![query, block(write_values)]),
        "DELETE" => ("delete", vec![query]),
        _ if rest.detail => ("first", vec![query]),
        _ => ("page", vec![query]),
    };
    let mut value =
        checker.model_operation(identity, rest.record, operation, &arguments, span, true)?;
    search_input(&mut value, rest.record, search_local, span);
    if entry.method == "PUT" && !empty_update {
        checker.model_returning(&mut value, rest.record);
    }
    Ok((statements, value, extra_effects, empty_update))
}

fn search_input(value: &mut Expression, record: usize, search: Option<(usize, usize)>, span: Span) {
    if let Some((position, local)) = search {
        let ExpressionKind::Builtin(_, parameters) = &mut value.kind else {
            unreachable!()
        };
        for parameter in parameters {
            if matches!(parameter.kind,ExpressionKind::Variable(index) if index==local) {
                *parameter = node(
                    span,
                    ExpressionKind::Builtin(
                        Builtin::ModelInput {
                            write: true,
                            record,
                            field: position,
                        },
                        vec![parameter.clone()],
                    ),
                    parameter.value_type.clone(),
                );
            } else if let ExpressionKind::Builtin(Builtin::ModelInput { field, write, .. }, _) =
                &mut parameter.kind
                && *field == position
            {
                *write = true;
            }
        }
    }
}

fn node(span: Span, kind: ExpressionKind, value_type: Type) -> Expression {
    Expression {
        kind,
        value_type,
        span,
        range: None,
        known_bool: None,
    }
}

fn required(
    checker: &mut Checker<'_>,
    statements: &mut Vec<Statement>,
    value: Expression,
    local: usize,
    error: Expression,
) {
    let span = value.span;
    let original = checker.bind(
        format!("#rest_optional_{}", checker.locals.len()),
        value.value_type.clone(),
        None,
        None,
        span,
    );
    statements.push(Statement::Assign {
        local: original,
        value,
    });
    statements.push(Statement::NonNull {
        value: checker.variable(original, span),
        local,
        error,
    });
}
