//! verify 的可信性来自受限调用链；Claims 本身不是已认证身份。
use super::*;

pub(super) fn check(
    functions: &[Option<Function>],
    definitions: &[Definition],
    modules: &[Module],
    calls: &calls::Calls<'_>,
) -> Vec<Diagnostic> {
    let Some(claims) = definitions
        .iter()
        .position(|d| d.name == "dever.auth.app.Claims")
    else {
        return Vec::new();
    };
    let mut errors = Vec::new();
    for (index, function) in functions.iter().enumerate() {
        let Some(function) = function else { continue };
        let signature = &function.signature;
        let source = &modules[signature.span.source];
        if source.role != Role::App
            || signature.inputs.len() != 1
            || signature.inputs[0].kind != Type::Named(claims)
        {
            continue;
        }
        let result = (|| {
            if function.transaction
                || function.effects.identity
                || function.effects.session
                || function.effects.request
                || function.effects.database_write
                || !function.effects.transaction_safe()
                || function.unknown_failures
                || index >= calls.concrete
            {
                return Err(Diagnostic::new(
                    "C014",
                    "Provider verify permits only values, clock reads and global Model reads",
                    signature.span,
                ));
            }
            identity(signature, definitions, modules)?;
            let forbidden = reachable_expression(index, functions, calls, |value| {
                uses_tenant_model(value, definitions)
            });
            if let Some(span) = forbidden {
                let mut error =
                    Diagnostic::new("C014", "Provider verify cannot read a tenant Model", span);
                error
                    .related
                    .push((signature.span, "Provider verify".into()));
                return Err(error);
            }
            Ok(())
        })();
        if let Err(error) = result {
            errors.push(error);
        }
    }
    errors
}

pub(super) fn tenant_models<'a>(
    value: &'a Expression,
    definitions: &'a [Definition],
) -> Option<impl Iterator<Item = usize> + 'a> {
    let ExpressionKind::Builtin(
        Builtin::Database {
            record,
            operation,
            relations,
            ..
        },
        _,
    ) = &value.kind
    else {
        return None;
    };
    let model = definitions[*record].model.as_ref().unwrap();
    let dependencies = match operation {
        DatabaseOp::Sql { index, .. } => model.sql[*index].dependencies.as_slice(),
        _ => &[],
    };
    Some(
        std::iter::once(*record)
            .chain(dependencies.iter().copied())
            .chain(relations.iter().map(|&index| model.relations[index].target))
            .filter(|&index| !definitions[index].model.as_ref().unwrap().global),
    )
}

pub(super) fn uses_tenant_model(value: &Expression, definitions: &[Definition]) -> bool {
    tenant_models(value, definitions).is_some_and(|mut models| models.next().is_some())
}

fn identity(
    signature: &Signature,
    definitions: &[Definition],
    modules: &[Module],
) -> Result<(), Diagnostic> {
    let invalid = || {
        Diagnostic::new(
            "C005",
            "Provider verify must return its own App identity with id: Text, user_id: UserModelId? and tenant_id: TenantModelId?",
            signature.span,
        )
    };
    let [output] = signature.outputs.as_slice() else {
        return Err(invalid());
    };
    let Type::Named(index) = output.kind else {
        return Err(invalid());
    };
    let definition = &definitions[index];
    let Shape::Record(fields) = &definition.shape else {
        return Err(invalid());
    };
    let owner = &modules[definition.span.unwrap().source];
    if owner.role != Role::App
        || !owner.same_domain(&modules[signature.span.source])
        || fields.len() != 3
        || fields.iter().any(|f| f.private || f.range.is_some())
    {
        return Err(invalid());
    }
    for (name, id) in [("id", false), ("user_id", true), ("tenant_id", true)] {
        let Some(field) = fields.iter().find(|f| f.name == name) else {
            return Err(invalid());
        };
        if if id {
            !matches!(&field.kind,Type::Optional(inner) if matches!(**inner,Type::ModelId(_)))
        } else {
            field.kind != Type::Text
        } {
            return Err(invalid());
        }
    }
    Ok(())
}
