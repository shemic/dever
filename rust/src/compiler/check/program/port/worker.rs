//! Worker 签名来自 Port；运行时只在外部边界解码具体字段，内部继续使用既有保证。
use super::*;
use crate::compiler::model::numeric::Number;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(in crate::compiler::check::program) fn check(
    signature: &Signature,
    checker: &mut Checker<'_>,
    ecosystem: &str,
    entry: &str,
    files: &[String],
    libraries: &[String],
    capabilities: &[String],
) -> Result<Body, Diagnostic> {
    let span = signature.span;
    let module = checker.types.module(span.source);
    let mut inputs = serde_json::Map::new();
    let mut outputs = serde_json::Map::new();
    let mut errors = serde_json::Map::new();
    for contract in checker
        .calls
        .ports
        .values()
        .filter(|f| module.same_domain(checker.types.module(f.span.source)))
    {
        let fields = checker.types.inputs(&contract.inputs)?;
        inputs.insert(
            contract.name.clone(),
            record(&fields, &checker.types.definitions, false, 0)?,
        );
        let fields = checker.types.fields(&contract.outputs)?;
        outputs.insert(
            contract.name.clone(),
            record(&fields, &checker.types.definitions, false, 0)?,
        );
        if let Some(fails) = &contract.fails {
            let Type::Named(index) = checker.types.reference(fails)? else {
                return Err(Diagnostic::new(
                    "C005",
                    "Port fails requires an error choice",
                    fails.span,
                ));
            };
            let definition = &checker.types.definitions[index];
            let Shape::Choice(variants) = &definition.shape else {
                return Err(Diagnostic::new(
                    "C005",
                    "Port fails requires an error choice",
                    fails.span,
                ));
            };
            for (variant, choice) in variants.iter().enumerate().filter(|(_, v)| v.error) {
                errors.insert(
                    format!("{}.{}", definition.name, choice.name),
                    record(&choice.fields, &checker.types.definitions, false, 0)?,
                );
                if contract.span == checker.calls.ports[&checker.caller].span {
                    checker.failures.insert(Failure::Choice(index, variant));
                }
            }
        }
    }
    let setting = checker
        .constants
        .settings
        .iter()
        .position(|s| s.adapter && s.field.span.source == span.source);
    let setting_schema = if let Some(index) = setting {
        checker.setting_references.push((index, span));
        schema(
            &checker.constants.settings[index].field.kind,
            &checker.types.definitions,
            true,
            0,
            span,
        )?
    } else {
        Value::Null
    };
    let mut contract = json!({"port":format!("{}.{}", module.component, module.domain), "adapter":module.topic.as_deref().unwrap_or("default"), "capabilities":capabilities, "operations":inputs.keys().collect::<Vec<_>>(), "inputs":inputs, "outputs":outputs, "errors":errors, "setting":setting_schema});
    contract["ecosystem"] = ecosystem.into();
    contract["libraries"] = json!(libraries);
    contract["files"] = json!(files);
    contract["schema"] = format!("{:x}", Sha256::digest(contract.to_string().as_bytes())).into();
    let value_type = match signature.outputs.as_slice() {
        [] => Type::Unit,
        [field] => field.kind.clone(),
        _ => Type::Outputs(checker.caller),
    };
    let value = Expression {
        kind: ExpressionKind::Builtin(
            Builtin::Worker {
                entry: entry.into(),
                contract: contract.to_string(),
                target: checker.caller,
                setting,
            },
            signature
                .inputs
                .iter()
                .enumerate()
                .map(|(i, f)| Expression {
                    kind: ExpressionKind::Variable(i),
                    value_type: f.kind.clone(),
                    range: f.guaranteed_range(),
                    known_bool: None,
                    span: f.span,
                })
                .collect(),
        ),
        value_type: value_type.clone(),
        range: None,
        known_bool: None,
        span,
    };
    let local = checker.locals.len();
    let mut temporary = signature.outputs.first().cloned().unwrap_or_else(|| Field {
        name: "worker_result".into(),
        kind: Type::Unit,
        private: false,
        range: None,
        span,
        model: None,
    });
    temporary.kind = value_type;
    checker.locals.push(temporary);
    let mut statements = vec![Statement::Assign { local, value }];
    let outputs = match signature.outputs.as_slice() {
        [] => Vec::new(),
        [_] => vec![local],
        fields => fields
            .iter()
            .enumerate()
            .map(|(field, contract)| {
                let target = checker.locals.len();
                checker.locals.push(contract.clone());
                statements.push(Statement::Assign {
                    local: target,
                    value: Expression {
                        kind: ExpressionKind::Field(
                            Box::new(Expression {
                                kind: ExpressionKind::Variable(local),
                                value_type: Type::Outputs(checker.caller),
                                range: None,
                                known_bool: None,
                                span,
                            }),
                            field,
                        ),
                        value_type: contract.kind.clone(),
                        range: contract.guaranteed_range(),
                        known_bool: None,
                        span: contract.span,
                    },
                });
                target
            })
            .collect(),
    };
    let flow = Some(
        statements
            .iter()
            .map(|_| FlowStep {
                parallel: None,
                kind: StepKind::Port,
                span,
            })
            .collect(),
    );
    Ok(Body::Statements {
        statements,
        outputs,
        flow,
    })
}

fn record(
    fields: &[Field],
    definitions: &[Definition],
    setting: bool,
    depth: usize,
) -> Result<Value, Diagnostic> {
    let fields = fields
        .iter()
        .map(|field| {
            if field.private {
                return Err(Diagnostic::new(
                    "C006",
                    "private fields cannot cross a Worker boundary",
                    field.span,
                ));
            }
            let mut value = schema(&field.kind, definitions, setting, depth, field.span)?;
            if let Some(range) = field.range {
                value["minimum"] = number(range.minimum).into();
                value["maximum"] = number(range.maximum).into();
            }
            Ok((field.name.clone(), value))
        })
        .collect::<Result<serde_json::Map<_, _>, _>>()?;
    Ok(json!({"type":"record", "fields":fields}))
}
fn schema(
    kind: &Type,
    definitions: &[Definition],
    setting: bool,
    depth: usize,
    span: crate::syntax::source::Span,
) -> Result<Value, Diagnostic> {
    if depth >= 64 {
        return Err(Diagnostic::new(
            "C005",
            "Worker schema exceeds 64 levels",
            span,
        ));
    }
    Ok(match kind {
        Type::List(inner) | Type::Optional(inner) => {
            json!({"type":if matches!(kind,Type::List(_)){"list"}else{"nullable"}, "value":schema(inner,definitions,setting,depth+1,span)?})
        }
        Type::Named(index) => match &definitions[*index].shape {
            Shape::Record(fields) => record(fields, definitions, setting, depth + 1)?,
            Shape::Choice(variants) if variants.iter().all(|v| v.fields.is_empty() && !v.error) => {
                json!({"type":"enum", "values":variants.iter().map(|v| &v.name).collect::<Vec<_>>()})
            }
            Shape::Choice(_) => {
                return Err(Diagnostic::new(
                    "C005",
                    "Worker choices must be payload-free and contain no error variants",
                    span,
                ));
            }
        },
        _ => json!({"type":match kind {
            Type::Bool=>"bool", Type::Int=>"int64", Type::Float=>"float64", Type::Decimal=>"decimal", Type::Text=>"text", Type::Json=>"json", Type::Uuid=>"uuid", Type::Id=>"id", Type::ModelId(_)=>"model_id", Type::DateTime=>"datetime", Type::Date=>"date", Type::Time=>"time", Type::Duration=>"duration", Type::Secret if setting=>"secret",
            _=>return Err(Diagnostic::new("C005", "Worker requires portable wire types; Secret belongs only in setting",span)),
        }}),
    })
}

fn number(value: Number) -> String {
    match value {
        Number::Int(value) => value.to_string(),
        Number::Decimal(value) => value.to_string(),
        Number::Float(_) => unreachable!("Float has no range contract"),
    }
}
