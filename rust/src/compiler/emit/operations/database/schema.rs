//! 结构检查与建表归启动/显式迁移入口；业务调用不重复执行 DDL。
use super::*;
use crate::compiler::emit::AppendCode;
pub(crate) fn emit(program: &Program, web: bool, text: &mut String) {
    if program.database_operations() || program.functions.iter().any(|function| {
        function.failures.iter().any(|failure| matches!(failure, Failure::Choice(index, _) if program.definitions[*index].name == "dever.database.app.Error"))
    }) {
        failures(program, text);
    }
    if !program.database_setup(web) {
        return;
    }

    let databases = program.databases();
    text.push_str("#[derive(Clone)]\npub struct Databases { pub storage:dever_runtime::auth::tenant::Storage,");
    if program.stages_files() {
        text.push_str("files:std::sync::Arc<dever_runtime::upload::Config>,");
    }
    if !program.jobs.is_empty() {
        text.push_str("execution:dever_runtime::job::Execution,");
    }
    text.push_str("}\n");
    text.push_str("fn database_needs_io(settings:&Settings)->bool {");
    text.push_str(
        &(0..databases.len())
            .map(|index| format!("settings.database.f{index}.needs_io()"))
            .collect::<Vec<_>>()
            .join(" || "),
    );
    text.push_str("}\n");
    for (database_index, binding) in databases.iter().enumerate() {
        let mut models = program
            .definitions
            .iter()
            .filter(|d| d.model.as_ref().is_some_and(|m| m.database == *binding))
            .collect::<Vec<_>>();
        models.sort_by_key(|d| d.model.as_ref().unwrap().order);
        for definition in &models {
            super::definition::emit(program, definition, text);
        }
        for (group, global) in [
            ("ALL", None),
            ("GLOBAL", Some(true)),
            ("TENANT", Some(false)),
        ] {
            let selected = models
                .iter()
                .filter(|d| global.is_none_or(|g| d.model.as_ref().unwrap().global == g))
                .collect::<Vec<_>>();
            text.append_code(format_args!("static {group}_SCHEMAS_{database_index}: &[(&str,dever_runtime::database::Sql)] = &[\n"));
            for definition in &selected {
                text.append_code(format_args!(
                    "({:?},SCHEMA_{}),\n",
                    definition.table(),
                    symbol(&definition.name)
                ));
            }
            let jobs =
                global != Some(true) && program.jobs.iter().any(|job| job.database == *binding);
            if jobs {
                for index in 0..3 {
                    text.append_code(format_args!(
                        "dever_runtime::job::schema::TABLES[{index}],\n"
                    ));
                }
            }
            text.push_str("];\n");
            text.append_code(format_args!("static {group}_PLANS_{database_index}: &[Option<&dever_runtime::database::Plan>] = &[\n"));
            for definition in &selected {
                text.append_code(format_args!("Some(&PLAN_{}),\n", symbol(&definition.name)));
            }
            if jobs {
                text.push_str("None,None,None,");
            }
            text.push_str("];\n");
        }
    }
    text.push_str("static DATABASE_SCHEMAS:&[dever_runtime::auth::tenant::Schema]=&[");
    for i in 0..databases.len() {
        text.append_code(format_args!("dever_runtime::auth::tenant::Schema{{all:ALL_SCHEMAS_{i},all_plans:ALL_PLANS_{i},global:GLOBAL_SCHEMAS_{i},global_plans:GLOBAL_PLANS_{i},tenant:TENANT_SCHEMAS_{i},tenant_plans:TENANT_PLANS_{i}}},\n"));
    }
    text.push_str("];\nasync fn open_database(settings:&Settings,scope:&dever_runtime::task::Scope,prepare:bool)->Result<Databases,dever_runtime::database::Error>{ let storage=dever_runtime::auth::tenant::Storage::open(scope,&settings.root,&[");
    for (index, name) in databases.iter().enumerate() {
        text.append_code(format_args!("({name:?},&settings.database.f{index}),"));
    }
    text.append_code(format_args!(
        "],DATABASE_SCHEMAS,settings.tenant.as_ref(),{},prepare).await?;",
        program.authorization()
    ));
    if program.authorization() {
        text.push_str("if prepare {");
        for (index, entry) in program
            .http
            .iter()
            .enumerate()
            .filter(|(_, e)| e.access == HttpAccess::Protected)
        {
            text.append_code(format_args!("let permission_{index}=format!(\"{}.{{}}.{}\",settings.api.routes[{index}].site);\n",
                format_args!("{}.{}", entry.component, entry.domain),
                entry.action));
        }
        text.push_str("dever_runtime::api::catalog::synchronize(scope,storage.control(),&[");
        for (index, entry) in program
            .http
            .iter()
            .enumerate()
            .filter(|(_, e)| e.access == HttpAccess::Protected)
        {
            text.append_code(format_args!("(&permission_{index},&settings.api.routes[{index}].site,{:?},{:?},{:?},{:?},{:?}),\n",
                entry.component, entry.domain, entry.action, entry.method,if entry.rest.is_some(){"rest"}else{"http"}));
        }
        text.push_str("]).await?;}");
    }
    text.push_str("Ok(Databases{storage,");
    if program.stages_files() {
        text.push_str(if web || !program.http.is_empty() {
            "files:settings.api.http.upload.as_ref().unwrap().clone(),"
        } else {
            "files:settings.upload.clone(),"
        });
    }
    if !program.jobs.is_empty() {
        text.push_str("execution:dever_runtime::job::Execution::System{tenant:None},");
    }
    text.push_str("})}\n");
}

fn failures(program: &Program, text: &mut String) {
    let error = program
        .definitions
        .iter()
        .find(|d| d.name == "dever.database.app.Error")
        .expect("database error library");
    let name = symbol(&error.name);
    let Shape::Choice(variants) = &error.shape else {
        unreachable!()
    };
    text.append_code(format_args!("fn database_failure(error: dever_runtime::database::Error) -> Failure {{ let message = format!(\"{{error:?}}\"); Failure::{name}(match error.kind {{\n"));
    for variant in variants {
        text.append_code(format_args!(
            "dever_runtime::database::Kind::{} => {name}::{}(message),\n",
            variant.name, variant.name
        ));
    }
    text.push_str("}) }\nasync fn finish_database<T>(context:&mut dever_runtime::database::Context,scope:&dever_runtime::task::Scope,owner:bool,result:Result<T,Failure>)->Result<T,Failure> { let cleanup=context.finish(scope,owner,result.is_ok()).await; match (result,cleanup) { (result,Ok(()))=>result, (Ok(_),Err(error))=>Err(database_failure(error)), (Err(primary),Err(cleanup))=>{scope.record_cleanup(cleanup);Err(primary)} } }\n");
}
