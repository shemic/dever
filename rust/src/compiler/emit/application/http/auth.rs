//! verify 只绑定已完成调用链检查的 App，默认权限直接调用运行库实时授权。
use super::*;
use crate::compiler::emit::AppendCode;

// 沿真实调用边（包括任务目标）收集名义 ID 合同，在配置绑定处核对 Provider。
pub(in crate::compiler::emit::application) fn identity_verifiers(
    program: &Program,
    root: usize,
) -> Vec<usize> {
    let mut required = BTreeSet::new();
    let mut pending = vec![root];
    let mut seen = BTreeSet::new();
    while let Some(target) = pending.pop() {
        if !seen.insert(target) {
            continue;
        }
        let expressions = match &program.functions[target].body {
            Body::Statements { statements, .. } => {
                statements.iter().map(Statement::value).collect::<Vec<_>>()
            }
            Body::Rule(rows) => rows.iter().flat_map(|row| &row.results).collect(),
            Body::Loop(iteration) => iteration.expressions().collect(),
            Body::Contract => Vec::new(),
            Body::Dispatch(dispatch) => dispatch.variants.iter().map(|v| &v.call).collect(),
        };
        for value in expressions {
            value.visit(&mut |value| {
                match value.kind {
                    ExpressionKind::Builtin(Builtin::Identity(IdentityOp::User(source)), _) => {
                        required.insert(("user_id", source));
                    }
                    ExpressionKind::Builtin(Builtin::Identity(IdentityOp::Tenant(source)), _) => {
                        required.insert(("tenant_id", source));
                    }
                    ExpressionKind::Builtin(Builtin::Authorization(operation), ref arguments)
                        if operation.user_argument() =>
                    {
                        if let Type::ModelId(source) = arguments[0].value_type {
                            required.insert(("user_id", source));
                        }
                    }
                    _ => {}
                }
                true
            });
        }
        pending.extend(
            program
                .calls
                .iter()
                .filter(|call| call.caller == target)
                .map(|call| call.target),
        );
    }
    verifiers(program)
        .iter()
        .enumerate()
        .filter_map(|(index, (_, function))| {
            let Type::Named(output) = function.signature.outputs[0].kind else {
                unreachable!()
            };
            let Shape::Record(fields) = &program.definitions[output].shape else {
                unreachable!()
            };
            required
                .iter()
                .all(|(name, source)| {
                    fields.iter().any(|field| {
                        field.name == *name
                            && field.kind == Type::Optional(Box::new(Type::ModelId(*source)))
                    })
                })
                .then_some(index)
        })
        .collect()
}
pub(super) fn verifiers(program: &Program) -> Vec<(usize, &Function)> {
    let Some(claims) = program
        .definitions
        .iter()
        .position(|d| d.name == "dever.auth.app.Claims")
    else {
        return Vec::new();
    };
    program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            f.signature.name.split('.').nth(2) == Some("app")
                && f.signature.inputs.len() == 1
                && f.signature.inputs[0].kind == Type::Named(claims)
        })
        .collect()
}
pub(super) fn emit(program: &Program, decisions: &[Ownership], text: &mut String) {
    if program.protected_http() {
        owner(program, text);
    }
    if !program
        .http
        .iter()
        .any(|entry| entry.access != HttpAccess::Public)
    {
        return;
    }
    text.append_code(format_args!("async fn api_verify(index:usize,claims:&dever_runtime::auth::Claims,task_scope:&dever_runtime::task::Scope,settings:&Settings{})->Result<dever_runtime::auth::Identity,dever_runtime::auth::Error>{{match index{{",if program.database_operations(){",database:&Databases"}else{""}));
    for (index, (target, function)) in verifiers(program).iter().enumerate() {
        let Type::Named(claims) = function.signature.inputs[0].kind else {
            unreachable!()
        };
        let Shape::Record(fields) = &program.definitions[claims].shape else {
            unreachable!()
        };
        text.append_code(format_args!(
            "{index}=>{{let input={}{{",
            symbol(&program.definitions[claims].name)
        ));
        for (i, field) in fields.iter().enumerate() {
            text.append_code(format_args!("f{i}:claims.{}.clone(),", field.name));
        }
        text.push_str("};");
        if function.effects.database {
            text.push_str("let mut db_context=dever_runtime::database::Context::default();");
        }
        text.append_code(format_args!(
            "let identity={}(",
            symbol(&function.signature.name)
        ));
        if function.test_trace {
            text.push_str("&mut None,");
        }
        if function.effects.scope() {
            text.push_str("task_scope,");
        }
        if function.effects.database {
            text.push_str("database,&mut db_context,");
        }
        if function.uses_settings {
            text.push_str("settings,");
        }
        if decisions[*target].parameters[0] != Storage::Owned {
            text.push('&');
        }
        text.push_str("input)");
        if function.effects.suspends {
            text.push_str(".await");
        }
        if !function.failures.is_empty() {
            text.push_str(".map_err(|error| {let error=api_failure(error);match error.status{401=>dever_runtime::auth::Error::Unauthorized,403=>dever_runtime::auth::Error::Forbidden,_=>dever_runtime::auth::Error::Database(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,error.reason))}})?");
        }
        text.push_str(";Ok(dever_runtime::auth::Identity{");
        let Type::Named(result) = function.signature.outputs[0].kind else {
            unreachable!()
        };
        let Shape::Record(fields) = &program.definitions[result].shape else {
            unreachable!()
        };
        for (i, field) in fields.iter().enumerate() {
            text.append_code(format_args!(
                "{}:identity.f{i}{},",
                field.name,
                if field.name == "id" {
                    ""
                } else {
                    ".map(|id|id.0)"
                }
            ));
        }
        text.push_str("})},");
    }
    text.push_str("_=>unreachable!(\"validated Provider binding\")}}\n");
}
pub(super) fn entry(entry: &HttpEntry, index: usize, program: &Program, text: &mut String) {
    if entry.access == HttpAccess::Public {
        return;
    }
    text.append_code(format_args!("let route=&settings.api.routes[{index}]; let site=&settings.api.sites[&route.site]; let provider=&settings.api.providers[site.auth.as_ref().unwrap()]; let identity=dever_runtime::auth::request::authenticate(&provider.provider,route.cookie.as_deref(),&request,&route.site,false,dever_runtime::value::calendar::DateTime::now().map_err(|error|ApiFailure::new(500,format!(\"{{error:?}}\")))?.millis()/1000,async |claims|api_verify(provider.verify,claims,task_scope,settings{}).await).await?.unwrap();",if program.database_operations(){",database"}else{""}));

    if program.database_operations() {
        text.push_str("let mut request_database=database.clone();request_database.storage=database.storage.select(task_scope,&identity).await?;let database=&request_database;");
    }
    if entry.access == HttpAccess::Protected {
        text.append_code(format_args!("let permission=format!(\"{}.{{}}.{}\",route.site);let mut access=database.storage.access(&identity,&mut db_context)?;access.authorize(task_scope,database.storage.control(),&permission).await?;",format_args!("{}.{}",entry.component,entry.domain),entry.action));
        if !program.jobs.is_empty() {
            text.push_str("let mut request_database=database.clone();request_database.execution=dever_runtime::job::Execution::user(&identity,permission);let database=&request_database;");
        }
    }
}

fn owner(program: &Program, text: &mut String) {
    let fields = [
        ("site", Type::Text),
        ("user_id", Type::Int),
        ("tenant", Type::Optional(Box::new(Type::Int))),
    ]
    .into_iter()
    .map(|(name, kind)| Field {
        model: None,
        name: name.into(),
        kind,
        range: None,
        private: false,
        span: program.http[0].span,
    })
    .collect::<Vec<_>>();
    text.push_str("struct OwnerArgs {f0:String,f1:i64,f2:Option<i64>}\n");
    wire::decode("OwnerArgs", &fields, program, text);
    text.append_code(format_args!("fn authorization_owner(input:&str,settings:&Settings)->Result<String,String>{{let args:OwnerArgs=wire::decode(input,true,false)?;if settings.api.sites.get(&args.f0).and_then(|site|site.auth.as_ref()).is_none(){{return Err(\"Owner requires a configured authenticated site\".into());}}wire::task_result(dever_runtime::task::run(database_needs_io(&settings), dever_runtime::task::DEFAULT_CAPACITY,async |scope|{{let database=open_database(settings,scope,false).await.map_err(|e|e.to_string())?;let storage=match args.f2{{Some(id)=>database.storage.select_id(scope,id).await.map_err(|e|e.to_string())?,None=>database.storage}};dever_runtime::auth::initialize_owner(scope,storage.authorization().map_err(|e|e.to_string())?,&args.f0,args.f1).await.map_err(|e|e.to_string())?;wire::response(&())}}).map_err(|e|e.to_string())?)}}\n\n"));
}
