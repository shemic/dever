//! HTTP 调用与 CMD 共享参数类型；一次解码后直接调用业务，不再经命令进程或 JSON 中转。
mod auth;
pub(super) mod multipart;
pub(super) mod rest;
use super::*;
use crate::compiler::emit::AppendCode;
pub(super) use auth::identity_verifiers;

pub(super) fn settings(program: &Program, web: bool, assignments: &mut String) {
    assignments.push_str("api:{let mut api=config.api.bind(path,&[");
    for entry in &program.http {
        assignments.append_code(format_args!(
            "({:?},{}),",
            entry.topic,
            entry.access != HttpAccess::Public || program.functions[entry.function].effects.session
        ));
    }
    assignments.push_str("],&[");
    for (_, function) in auth::verifiers(program) {
        assignments.append_code(format_args!(
            "{:?},",
            function.signature.name.replace(".app.", ".")
        ));
    }
    assignments.push_str("])?;");
    for (index, entry) in program.http.iter().enumerate() {
        if program.functions[entry.function].effects.cookie {
            assignments.append_code(format_args!("if api.routes[{index}].cookie.is_none(){{return Err(\"Cookie operations require a configured Provider Cookie\".into());}}"));
        }
        for function in entry
            .functions()
            .filter(|f| program.functions[*f].effects.identity)
        {
            let allowed = identity_verifiers(program, function);
            assignments.append_code(format_args!("let provider=&api.providers[api.sites[&api.routes[{index}].site].auth.as_ref().unwrap()]; let allowed:&[usize]=&{allowed:?}; if !allowed.contains(&provider.verify){{return Err({:?}.into());}}", format!("Provider identity types do not match {}", entry.path)));
        }
    }
    if web {
        assignments.push_str("api.bind_web(web_assets(),&[");
        for entry in &program.http {
            assignments.append_code(format_args!(
                "({:?},{}),",
                entry.path,
                entry.rest.as_ref().is_some_and(|r| r.detail)
            ));
        }
        assignments.push_str("])?;");
    } else {
        assignments.push_str("api.bind_web(&[],&[])?;");
    }
    if program.uses_upload() || program.stages_files() {
        assignments.push_str("if api.http.upload.is_none(){return Err(\"Upload requires http.upload configuration\".into());}");
    }
    assignments.push_str("api},");
}

pub(super) fn emit(program: &Program, decisions: &[Ownership], web: bool, text: &mut String) {
    if program.http.is_empty() && !web {
        return;
    }
    text.push_str("use dever_runtime::api::{self,Error as ApiFailure};\n");
    let raw = if program.uses_upload() {
        ",body:api::Body"
    } else {
        ""
    };
    let fallible =
        program.database_operations() || program.functions.iter().any(|f| !f.failures.is_empty());
    if fallible {
        text.push_str("fn api_failure(error:Failure)->ApiFailure {let status=match &error {Failure::Api(error)=>match error {ApiError::Invalid=>400,ApiError::Unauthorized=>401,ApiError::Forbidden=>403,ApiError::NotFound=>404,ApiError::Conflict=>409,ApiError::TooManyRequests=>429},");
        if program.database_operations() {
            let definition = program
                .definitions
                .iter()
                .find(|d| d.name == "dever.database.app.Error")
                .unwrap();
            let name = symbol(&definition.name);
            text.append_code(format_args!("Failure::{name}({name}::NotFound(_))=>404,Failure::{name}({name}::Constraint(_))=>409,Failure::{name}({name}::InvalidData(_))=>400,"));
        }
        text.push_str("_=>500}; ApiFailure::new(status,format!(\"{error:?}\"))}\n");
    }
    auth::emit(program, decisions, text);
    rest::outputs(program, text);
    for (index, entry) in program.http.iter().enumerate() {
        let function = &program.functions[entry.function];
        let name = symbol(&function.signature.name);
        let database = if program.database_operations() {
            ",database:&Databases"
        } else {
            ""
        };
        let detail = if entry.rest.as_ref().is_some_and(|r| r.detail) {
            ",id:i64"
        } else {
            ""
        };
        text.append_code(format_args!("async fn api_{index}(mut request:api::IncomingRequest{raw}, task_scope:&dever_runtime::task::Scope,settings:&Settings,peer:std::net::SocketAddr{database}{detail})->Result<dever_runtime::http::Response,ApiFailure>{{ if !settings.api.accepts({index},&request) {{return Err(ApiFailure::new(404,\"unknown site host\"));}} "));
        if program.database_operations() {
            text.push_str("let mut db_context=dever_runtime::database::Context::default();");
        }
        auth::entry(entry, index, program, text);
        if function.effects.session {
            text.append_code(format_args!("let session=std::sync::Arc::new(api::Session::new(&settings.api,{index},&request,{})?);",entry.access == HttpAccess::Public && function.effects.cookie));
        }
        if entry
            .functions()
            .any(|f| program.functions[f].effects.identity)
        {
            text.push_str("let identity=std::sync::Arc::new(identity);");
        }
        if function.effects.entry_namespace {
            text.append_code(format_args!(
                "let entry_namespace=dever_runtime::auth::Namespace{{component:{:?},domain:{:?}}};",
                entry.component, entry.domain
            ));
        }
        let signature = &function.signature;
        let upload = signature.inputs.iter().any(|f| f.kind == Type::Upload);
        if program.uses_upload() && !upload {
            text.push_str("request.body=api::collect_body(body).await?;");
        }
        if upload {
            multipart::decode(entry, program, text);
        } else if entry.rest.is_some() {
            rest::decode(entry, program, text);
        } else if matches!(entry.method.as_str(), "GET" | "DELETE") {
            text.append_code(format_args!("let args:Args_{name}=api::query(&request)?;"));
        } else {
            let dynamic = signature
                .inputs
                .iter()
                .any(|f| crate::compiler::check::wire::dynamic(&f.kind, &program.definitions));
            let sensitive = signature.inputs.iter().any(|f| program.sensitive(&f.kind));
            text.append_code(format_args!(
                "let args:Args_{name}=api::json(&request,{},{dynamic},{sensitive})?;",
                crate::compiler::check::wire::shallow(&signature.inputs, program)
            ));
        }
        if entry
            .functions()
            .any(|f| program.functions[f].effects.request)
        {
            text.append_code(format_args!("let request_context=std::sync::Arc::new(api::RequestContext::new(request,peer,settings.api.http.limits.header_bytes as usize,&settings.api.routes[{index}]));"));
        }
        let transaction = function.effects.database_write && !entry.long;
        if transaction {
            text.push_str("let owner=db_context.enter();");
        }
        text.push_str("let value=");
        if transaction && function.failures.is_empty() {
            text.push_str("Ok::<_,Failure>(");
        }
        rest::call(entry, program, decisions, text);
        if transaction && function.failures.is_empty() {
            text.push(')');
        }
        if transaction {
            text.push_str("; let value=finish_database(&mut db_context,task_scope,owner,value).await.map_err(api_failure)?");
        } else if !function.failures.is_empty() {
            text.push_str(".map_err(api_failure)?");
        }
        text.push_str("; let body=(||->Result<Vec<u8>,String> {");
        for (i, field) in signature
            .outputs
            .iter()
            .enumerate()
            .filter(|_| entry.rest.is_none())
        {
            wire::finite(
                &field.kind,
                &if signature.outputs.len() == 1 {
                    "value".into()
                } else {
                    format!("value.f{i}")
                },
                program,
                text,
            );
        }
        if entry.rest.is_some() {
            rest::response(entry, program, text);
        } else if signature
            .outputs
            .iter()
            .any(|f| crate::compiler::check::wire::dynamic(&f.kind, &program.definitions))
        {
            text.push_str("wire::json::response_body(");
            json::response_value(&signature.outputs, &name, program, text);
            text.push(')');
        } else {
            text.push_str("wire::json::response_body(|output| output.value(&value))");
        }
        text.push_str("})().map_err(ApiFailure::from)?;let mut response=api::response(Ok(body));");
        if function.effects.response_headers {
            text.push_str("response.headers.extend(request_context.take_headers());");
        }
        if function.effects.cookie {
            text.push_str("response.headers.extend(session.take_headers());");
        }
        text.push_str("Ok(response) }\n");
    }
    server(program, web, text);
}

fn server(program: &Program, web: bool, text: &mut String) {
    let all = if program.jobs.is_empty() {
        ""
    } else {
        ",all:bool"
    };
    text.append_code(format_args!(
        "fn run_api(settings:Settings{all})->Result<String,String>{{"
    ));
    if let Some(entry) = program
        .http
        .iter()
        .find(|entry| entry.tenant_model.is_some())
    {
        text.append_code(format_args!(
            "if settings.tenant.is_some(){{return Err({:?}.into());}}",
            entry.tenant_error()
        ));
    }
    text.push_str("wire::task_result(dever_runtime::task::run(true, dever_runtime::task::DEFAULT_CAPACITY,async |scope| {");
    if program.database_setup(web) {
        let target = if program.database_operations() {
            "let database="
        } else {
            ""
        };
        text.append_code(format_args!("{target}open_database(&settings,scope,settings.database.create).await.map_err(|e|e.to_string())?;"));
    }
    if !program.jobs.is_empty() {
        text.push_str("let workers=if all{start_workers(scope,&database,&settings).await?}else{Vec::new()};let shutdown_ms=settings.job.shutdown_ms;");
    }
    text.push_str("let tls=settings.api.tls().map_err(|e|e.to_string())?;let limits=settings.api.http.limits;let http_shutdown=std::time::Duration::from_millis(settings.api.http.shutdown_ms); let listener=dever_runtime::net::listen(&settings.api.http.host,settings.api.http.port,scope).await.map_err(|e|e.to_string())?;");
    let scheduled = program.database_operations()
        || program
            .http
            .iter()
            .any(|entry| program.functions[entry.function].effects.scope());
    if program.uses_upload() {
        text.push_str("let serving=api::serve_upload(scope,&listener,&limits,tls.as_ref(),http_shutdown,move |request,body,request_scope,peer|{let settings=settings.clone();");
    } else {
        text.append_code(format_args!("let serving=api::serve::<{scheduled},_,_>(scope,&listener,&limits,tls.as_ref(),http_shutdown,move |request,request_scope,peer|{{let settings=settings.clone();"));
    }
    if program.database_operations() {
        text.push_str("let database=database.clone();");
    }
    text.push_str("async move {let path=request.path(); let result=match (request.method(),path){");
    for (index, entry) in program.http.iter().enumerate() {
        if entry.rest.is_some() {
            continue;
        }
        text.append_code(format_args!(
            "({:?},{:?})=>api_{index}(request{},&request_scope,&settings,peer{}).await,",
            entry.method,
            entry.path,
            if program.uses_upload() { ",body" } else { "" },
            if program.database_operations() {
                ",&database"
            } else {
                ""
            }
        ));
    }
    rest::routes(program, text);
    if web {
        text.push_str("_=>settings.api.web_response(&request)");
    } else {
        text.push_str("_=>Err(ApiFailure::new(404,\"unknown API route\"))");
    }
    text.push_str(
        "}; Ok(match result{Ok(response)=>response,Err(error)=>api::response(Err(error))})}});",
    );
    if program.jobs.is_empty() {
        text.push_str("serving.await");
    } else {
        text.push_str("api::with_workers(serving,workers,shutdown_ms).await");
    }
    text.push_str(".and_then(api::Drain::result).map_err(|e|e.to_string())?; Ok::<_,String>(\"API stopped\".into())}).map_err(|e|e.to_string())?)}\n");
}

fn invoke(target: usize, program: &Program, decisions: &[Ownership], text: &mut String) {
    let function = &program.functions[target];
    text.append_code(format_args!("{}(", symbol(&function.signature.name)));
    if function.test_trace {
        text.push_str("&mut None,");
    }
    if function.effects.request {
        text.push_str("&request_context,");
    }
    if function.effects.identity {
        text.push_str("&identity,");
    }
    if function.effects.session {
        text.push_str("&session,");
    }
    if function.effects.entry_namespace {
        text.push_str("&entry_namespace,");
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
    arguments(function, &decisions[target], text);
    text.push(')');
    if function.effects.suspends {
        text.push_str(".await");
    }
}
