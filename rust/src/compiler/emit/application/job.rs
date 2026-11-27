//! worker 直接调用已检查的 App；业务与确认共用一个执行器，外部动作仅允许 long。
use super::*;
use crate::compiler::emit::AppendCode;
use sha2::{Digest, Sha256};

pub(super) fn declarations(program: &Program, text: &mut String) {
    for (index, job) in program.jobs.iter().enumerate() {
        let payload = job.inputs.first().map_or_else(
            || "Unit".into(),
            |input| format!("{}:{:?}", schema(program, &input.kind), input.range),
        );
        let schema = format!(
            "{:x}",
            Sha256::digest(format!("{}:{payload}", job.long).as_bytes())
        );
        text.append_code(format_args!(
            "static JOB_SCHEMA_{index}: &str = {schema:?};\n"
        ));
    }
    for (database, binding) in program.databases().iter().enumerate() {
        if !program.jobs.iter().any(|job| job.database == *binding) {
            continue;
        }
        text.append_code(format_args!(
            "static JOB_ENTRIES_{database}: &[dever_runtime::job::Entry] = &[\n"
        ));
        for (index, job) in program
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, job)| job.database == *binding)
        {
            text.append_code(format_args!("dever_runtime::job::Entry {{target:{:?},schema:JOB_SCHEMA_{index},long:{},policy:dever_runtime::job::Policy {{retries:{},timeout_ms:{}}}}},\n",job.name,job.long,job.retries,job.timeout_ms));
        }
        text.push_str("];\n");
    }
}

pub(super) fn handler(program: &Program, decisions: &[Ownership], text: &mut String) {
    if program.jobs.is_empty() {
        return;
    }
    text.push_str("async fn execute_job(claim:std::sync::Arc<dever_runtime::job::Claim>,executor:dever_runtime::database::Executor,scope:dever_runtime::task::Scope,mut database:Databases,settings:Settings)->Result<dever_runtime::database::Executor,dever_runtime::job::Failure> { use dever_runtime::job::Failure as JobFailure;let tenant=if claim.execution_tenant==0{None}else{Some(claim.execution_tenant)};if let Some(id)=tenant{database.storage=database.storage.select_id(&scope,id).await.map_err(|cause|match cause{dever_runtime::auth::Error::Database(_)=>JobFailure::handler(cause),_=>JobFailure::blocked(cause)})?;}database.execution=dever_runtime::job::Execution::System{tenant};");
    if program.protected_http() {
        text.push_str("let (identity,permission)=claim.revalidate(database.storage.tenant(),async |name,claims| {let provider=settings.api.providers.get(name).ok_or(dever_runtime::auth::Error::InvalidProvider)?; if settings.api.sites.get(&claims.site).and_then(|site|site.auth.as_deref())!=Some(name){return Err(dever_runtime::auth::Error::Unauthorized);} api_verify(provider.verify,claims,&scope,&settings,&database).await }).await?;");
        text.push_str("let executor=if let Some(identity)=identity.as_ref() {let permission=permission.unwrap();let executor=database.storage.authorize_job(&scope,&identity,&permission,executor).await.map_err(|cause|match cause{dever_runtime::auth::Error::Database(_)=>JobFailure::handler(cause),_=>JobFailure::blocked(cause)})?;database.execution=dever_runtime::job::Execution::user(&identity,permission);executor}else{executor};");
    } else {
        text.push_str("if !matches!(claim.decode_execution(database.storage.tenant())?,dever_runtime::job::Execution::System{..}){return Err(JobFailure::blocked(dever_runtime::auth::Error::InvalidProvider));}");
    }
    let needs_identity = program.jobs.iter().any(|job| {
        program
            .functions
            .iter()
            .any(|function| function.signature.name == job.target && function.effects.identity)
    });
    if needs_identity {
        text.push_str(if program.protected_http() {
            "let identity=identity.map(std::sync::Arc::new);"
        } else {
            "let identity:Option<std::sync::Arc<dever_runtime::auth::Verified>>=None;"
        });
    }
    text.push_str("match claim.target.as_str() {\n");
    for job in &program.jobs {
        let target = program
            .functions
            .iter()
            .position(|f| f.signature.name == job.target)
            .unwrap();
        let function = &program.functions[target];
        text.append_code(format_args!("{:?} => {{\n", job.name));
        if function.effects.identity {
            text.push_str("let identity=identity.as_ref().ok_or_else(||JobFailure::blocked(\"Job requires a verified user identity\"))?;");
            if program.protected_http() {
                let allowed = super::http::identity_verifiers(program, target);
                text.append_code(format_args!("let allowed:&[usize]=&{allowed:?}; if !allowed.contains(&settings.api.providers[identity.provider()].verify){{return Err(JobFailure::blocked(\"Provider identity types do not match Job\"));}}"));
            }
        }

        if let Some(input) = job.inputs.first() {
            let decode = if crate::compiler::check::wire::dynamic(&input.kind, &program.definitions)
            {
                "wire::decode_dynamic(&claim.payload,false)".into()
            } else {
                format!(
                    "wire::decode(&claim.payload,{},false)",
                    crate::compiler::check::wire::shallow(&job.inputs, program)
                )
            };
            text.append_code(format_args!(
                "let payload:{}={decode}.map_err(JobFailure::blocked)?;\n",
                types::name(&input.kind, Storage::Owned, program)
            ));
        } else {
            text.push_str(
                "let _:()=wire::decode(&claim.payload,true,false).map_err(JobFailure::blocked)?;",
            );
        }
        // long 没有整体事务，执行阶段不占用仅供确认使用的空闲连接。
        if job.long {
            text.push_str("drop(executor);");
        }
        if function.effects.database {
            text.push_str(if job.long {
                "let mut db_context=dever_runtime::database::Context::default();"
            } else {
                "let mut db_context=dever_runtime::database::Context::from_executor(executor);"
            });
        }
        text.append_code(format_args!("{}(", symbol(&function.signature.name)));
        if function.test_trace {
            text.push_str("&mut None,");
        }
        if function.effects.identity {
            text.push_str("identity,");
        }
        if function.effects.scope() {
            text.push_str("&scope,");
        }
        if function.effects.database {
            text.push_str("&database,&mut db_context,");
        }
        if function.uses_settings {
            text.push_str("&settings,");
        }
        if !job.inputs.is_empty() {
            text.push_str(if decisions[target].parameters[0] == Storage::Owned {
                "payload"
            } else {
                "&payload"
            });
        }
        text.push(')');
        if function.effects.suspends {
            text.push_str(".await");
        }
        if !function.failures.is_empty() {
            text.push_str(".map_err(|error|JobFailure::handler(format!(\"{error:?}\")))?");
        }
        text.push(';');
        if job.long {
            if function.effects.database {
                text.push_str("drop(db_context);");
            }
            let database = program
                .databases()
                .iter()
                .position(|name| *name == job.database)
                .unwrap();
            text.append_code(format_args!("database.storage.model({database}).map_err(JobFailure::handler)?.acquire().await.map_err(JobFailure::handler)"));
        } else if function.effects.database {
            text.push_str("db_context.into_executor().map_err(JobFailure::handler)");
        } else {
            text.push_str("Ok(executor)");
        }
        text.push_str("},\n");
    }
    text.push_str("_=>Err(JobFailure::blocked(\"unknown Job target\")) }}\n");
}

pub(super) fn emit(program: &Program, decisions: &[Ownership], text: &mut String) {
    if program.jobs.is_empty() {
        return;
    }
    handler(program, decisions, text);
    text.push_str("async fn start_workers(scope:&dever_runtime::task::Scope,database:&Databases,settings:&Settings)->Result<Vec<dever_runtime::job::Workers>,String>{let mut workers=Vec::new();");
    for (index, binding) in program.databases().iter().enumerate() {
        if !program.jobs.iter().any(|job| job.database == *binding) {
            continue;
        }
        let schedules = schedules(program, binding);
        text.append_code(format_args!("{{ let handler_database=database.clone();let handler_settings=settings.clone();let handler=move |claim,executor,scope|execute_job(claim,executor,scope,handler_database.clone(),handler_settings.clone());let schedules=vec![{schedules}];let worker=if database.storage.tenant_enabled(){{dever_runtime::job::start_tenants(scope,database.storage.clone(),{index},settings.job.clone(),JOB_ENTRIES_{index},schedules,handler)}}else{{dever_runtime::job::start(scope,database.storage.global({index}).clone(),None,settings.job.clone(),JOB_ENTRIES_{index},schedules,handler)}}.map_err(|error|error.to_string())?;workers.push(worker);}}\n"));
    }
    text.push_str("Ok(workers)}\nfn run_workers(settings:Settings)->Result<String,String>{wire::task_result(dever_runtime::task::run(true, dever_runtime::task::DEFAULT_CAPACITY,async |scope|{let database=open_database(&settings,scope,settings.database.create).await.map_err(|e|e.to_string())?; let workers=start_workers(scope,&database,&settings).await?;dever_runtime::job::serve(workers,settings.job.shutdown_ms).await.map_err(|error|error.to_string())?; Ok::<_,String>(String::from(\"workers stopped\"))}).map_err(|error|error.to_string())?) }\n");
}

// 只纳入稳定的 wire 合同，不使用源码位置、函数序号或生成类型编号。
fn schema(program: &Program, kind: &Type) -> String {
    match kind {
        Type::List(inner) => format!("List<{}>", schema(program, inner)),
        Type::Optional(inner) => format!("{}?", schema(program, inner)),
        Type::ModelId(source) => format!(
            "{}.id",
            program
                .definitions
                .iter()
                .find(|d| d.model.is_some() && d.span.unwrap().source == *source)
                .unwrap()
                .name
        ),
        Type::Named(index) => {
            let definition = &program.definitions[*index];
            let fields = match &definition.shape {
                Shape::Record(fields) => fields
                    .iter()
                    .map(|f| format!("{}:{}:{:?}", f.name, schema(program, &f.kind), f.range))
                    .collect::<Vec<_>>()
                    .join(","),
                Shape::Choice(variants) => variants
                    .iter()
                    .map(|v| v.name.as_str())
                    .collect::<Vec<_>>()
                    .join("|"),
            };
            format!("{}{{{fields}}}", definition.name)
        }
        _ => format!("{kind:?}"),
    }
}

fn schedules(program: &Program, binding: &str) -> String {
    program.jobs.iter().enumerate().filter(|(_,job)|job.database==binding).filter_map(|(i,job)|job.cron.as_ref().map(|cron|format!("dever_runtime::job::Schedule::new({:?},JOB_SCHEMA_{i},{cron:?},dever_runtime::job::Policy {{retries:{},timeout_ms:{}}}).map_err(|error|error.to_string())?",job.name,job.retries,job.timeout_ms))).collect::<Vec<_>>().join(",")
}

pub(super) fn testing(program: &Program, text: &mut String) {
    if program.jobs.is_empty() {
        return;
    }
    text.append_code(format_args!("async fn test_drain(scope:&dever_runtime::task::Scope,database:&Databases,context:&mut dever_runtime::database::Context,settings:&Settings,limit:i64)->Result<i64,String>{{ if !(1..=10000).contains(&limit) {{return Err(\"Job drain limit must be 1..10000\".into());}} context.finish(scope,true,true).await.map_err(|cause|cause.to_string())?;let mut count=0; loop{{let before=count;\n"));
    for (index, binding) in program.databases().iter().enumerate() {
        if !program.jobs.iter().any(|job| job.database == *binding) {
            continue;
        }
        let schedules = schedules(program, binding);
        text.append_code(format_args!("{{let job_database=database.clone();let job_settings=settings.clone();let handler=move |claim,executor,scope|execute_job(claim,executor,scope,job_database.clone(),job_settings.clone());count+=dever_runtime::job::drain(scope,database.storage.global({index}),&settings.job,JOB_ENTRIES_{index},&[{schedules}],limit-count,handler).await.map_err(|cause|cause.to_string())?;if count==limit{{break;}}}}\n"));
    }
    text.push_str("if count==before{break;} } Ok(count)}\n");
}
