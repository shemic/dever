//! 按类型依赖一次解析有效定义；错误类型没有可供内部代码使用的替代结构。

use super::*;
use crate::compiler::check::calls;

pub(super) fn analyze<'a>(
    declarations: &[ast::Declaration],
    modules: &'a [Module],
) -> (Types<'a>, Vec<Diagnostic>) {
    let all = declarations;
    let declarations = declarations
        .iter()
        .filter_map(|item| match item {
            ast::Declaration::Type(item) | ast::Declaration::AdapterSetting(item) => Some(item),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut names = HashMap::new();
    let mut invalid = HashSet::new();
    let mut diagnostics = Vec::new();
    let identities = declarations
        .iter()
        .map(|declaration| modules[declaration.span.source].qualify(&declaration.name))
        .collect::<Vec<_>>();
    for (index, declaration) in declarations.iter().enumerate() {
        if identities[index] == model::COLLECTION_ERROR_NAME {
            diagnostics.push(Diagnostic::new(
                "C004",
                "a built-in type cannot be redefined",
                declaration.span,
            ));
            invalid.insert(index);
            continue;
        }
        if let Err(error) = name(declaration) {
            diagnostics.push(error);
            invalid.insert(index);
            continue;
        }
        if let Some(previous) = names.insert(identities[index].clone(), index) {
            let mut error = Diagnostic::new("C001", "duplicate type name", declaration.span);
            error
                .related
                .push((declarations[previous].span, "first definition".into()));
            diagnostics.push(error);
            invalid.extend([previous, index]);
        }
    }
    let models = database::models(&declarations, modules);
    let mut edges = vec![Vec::new(); declarations.len()];
    for (index, declaration) in declarations.iter().enumerate() {
        let mut pending = match &declaration.body {
            ast::TypeBody::Record(fields) => {
                fields.iter().map(|field| &field.kind).collect::<Vec<_>>()
            }
            ast::TypeBody::Choice(variants) => variants
                .iter()
                .flat_map(|variant| variant.fields.iter().map(|field| &field.kind))
                .collect(),
        };
        while let Some(reference) = pending.pop() {
            if let Some(&target) =
                names.get(&modules[reference.span.source].reference(&reference.name))
            {
                edges[index].push((target, reference.span));
            }
            pending.extend(&reference.arguments);
        }
    }
    let (order, error) =
        calls::partial_order(&edges, &identities, "recursive types are not allowed");
    diagnostics.extend(error);
    let mut types = Types {
        jobs: Vec::new(),
        definitions: vec![model::Definition {
            related: false,
            model: None,
            name: model::COLLECTION_ERROR_NAME.into(),
            shape: model::Shape::Choice(vec![model::Variant {
                name: "DuplicateKey".into(),
                fields: Vec::new(),
                error: true,
                display_name: None,
                label: None,
            }]),
            span: None,
        }],
        error_types: vec![true],
        names: [(model::COLLECTION_ERROR_NAME.into(), model::COLLECTION_ERROR)].into(),
        walks: HashMap::new(),
        related: HashMap::new(),
        models,
        modules,
    };
    for index in order {
        if invalid.contains(&index) {
            continue;
        }
        let declaration = declarations[index];
        match types
            .prepare_type(declaration)
            .and_then(|()| shape(&types, declaration))
        {
            Ok(shape) => {
                let identity = identities[index].clone();
                types
                    .names
                    .insert(identity.clone(), types.definitions.len());
                types
                    .error_types
                    .push(structure::has_errors(&shape, &types.error_types));
                types.definitions.push(model::Definition {
                    related: false,
                    model: None,
                    name: identity,
                    shape,
                    span: Some(declaration.span),
                });
            }
            Err(error) => diagnostics.push(error),
        }
    }
    types
        .models
        .retain(|_, (_, record)| types.names.contains_key(record));
    diagnostics.extend(types.model_bindings(all, modules));
    diagnostics.extend(types.model_constraints(all));
    diagnostics.extend(types.model_initialization(all));
    diagnostics.extend(types.model_pages());
    diagnostics.extend(types.model_sql(all));
    diagnostics.extend(types.model_relations(all));
    for declaration in all {
        if !matches!(
            declaration,
            ast::Declaration::Type(_) | ast::Declaration::AdapterSetting(_)
        ) && let Err(error) = types.prepare(declaration)
        {
            diagnostics.push(error);
        }
    }
    diagnostics.extend(types.jobs(all));
    (types, diagnostics)
}

fn name(declaration: &ast::TypeDeclaration) -> Result<(), Diagnostic> {
    names::validate(&declaration.name, Style::Type, declaration.span)?;
    if matches!(
        declaration.name.as_str(),
        "Bool"
            | "Int"
            | "Float"
            | "Decimal"
            | "Text"
            | "Bytes"
            | "List"
            | "Map"
            | "MapEntry"
            | "Walk"
            | "Related"
            | "Json"
            | "Secret"
            | "Id"
            | "Uuid"
            | "DateTime"
            | "Date"
            | "Time"
            | "Duration"
            | "Task"
            | "Group"
            | "Channel"
            | "Stream"
            | "AsyncStream"
            | "File"
            | "Socket"
            | "Listener"
            | "ClientTls"
            | "ServerTls"
            | "HttpClient"
            | "HttpReply"
            | "WebSocket"
            | "Upload"
    ) {
        return Err(Diagnostic::new(
            "C004",
            "a built-in type name cannot be redefined",
            declaration.span,
        ));
    }
    Ok(())
}

fn shape(
    types: &Types<'_>,
    declaration: &ast::TypeDeclaration,
) -> Result<model::Shape, Diagnostic> {
    let fields = match &declaration.body {
        ast::TypeBody::Record(fields) => fields.iter().collect::<Vec<_>>(),
        ast::TypeBody::Choice(variants) => variants.iter().flat_map(|v| &v.fields).collect(),
    };
    for field in fields {
        if types.reference(&field.kind)? == model::Type::Upload {
            return Err(Diagnostic::new(
                "C014",
                "Upload cannot be stored in a record or choice",
                field.span,
            ));
        }
    }
    Ok(match &declaration.body {
        ast::TypeBody::Record(fields) => {
            model::Shape::Record(types.model_fields(declaration, fields)?)
        }
        ast::TypeBody::Choice(variants) => {
            let mut names = HashSet::new();
            let variants = variants
                .iter()
                .map(|variant| {
                    names::validate(&variant.name, Style::Type, variant.span)?;
                    if !names.insert(&variant.name) {
                        return Err(Diagnostic::new(
                            "C001",
                            "duplicate choice variant",
                            variant.span,
                        ));
                    }
                    if (variant.label.is_some() || variant.display_name.is_some())
                        && !variant.fields.is_empty()
                    {
                        return Err(Diagnostic::new(
                            "C005",
                            "choice labels require a variant without payload",
                            variant.span,
                        ));
                    }
                    if variant.fields.iter().any(|field| field.private) {
                        return Err(Diagnostic::new(
                            "C005",
                            "choice payload fields cannot be private",
                            variant.span,
                        ));
                    }
                    Ok(model::Variant {
                        name: variant.name.clone(),
                        fields: types.fields(&variant.fields)?,
                        error: variant.error,
                        label: variant.label.clone(),
                        display_name: variant.display_name.clone(),
                    })
                })
                .collect::<Result<_, Diagnostic>>()?;
            model::Shape::Choice(variants)
        }
    })
}
