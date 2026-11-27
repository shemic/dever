//! 租户管理是显式命令，输入与业务入口复用 wire 边界。
use super::*;

pub(super) fn select_command(
    components: &[String],
    protected: &BTreeSet<&str>,
    jobs: bool,
    text: &mut String,
) {
    text.push_str("if let Some(id)=tenant{database.storage=database.storage.select_id(task_scope,id).await.map_err(|error|error.to_string())?;");
    // 只有已有权限目录登记的组件才有启停状态。
    let components: Vec<_> = components
        .iter()
        .filter(|name| protected.contains(name.as_str()))
        .collect();
    if !components.is_empty() {
        text.append_code(format_args!("database.storage.require_components(task_scope,id,&{components:?}).await.map_err(|error|error.to_string())?;"));
    }
    if jobs {
        text.push_str("database.execution=dever_runtime::job::Execution::System{tenant:Some(id)};");
    }
    text.push_str("}else if database.storage.tenant_enabled(){return Err(\"this CMD requires --tenant <id>\".into());}");
}

pub(super) fn emit(program: &Program, web: bool, text: &mut String) {
    if !program.database_setup(web) {
        return;
    }
    let span = program
        .definitions
        .iter()
        .find(|d| d.model.is_some())
        .and_then(|d| d.span)
        .or_else(|| program.http.first().map(|e| e.span))
        .or_else(|| program.jobs.first().map(|e| e.span))
        .or_else(|| program.commands.first().map(|e| e.span))
        .unwrap();
    let fields = |values: &[(&str, Type)]| {
        values
            .iter()
            .map(|(name, kind)| Field {
                model: None,
                name: (*name).into(),
                kind: kind.clone(),
                range: None,
                private: false,
                span,
            })
            .collect::<Vec<_>>()
    };
    text.push_str("struct TenantArgs {f0:i64}\n");
    wire::decode(
        "TenantArgs",
        &fields(&[("tenant", Type::Int)]),
        program,
        text,
    );
    if program.protected_http() {
        text.push_str("struct ComponentArgs {f0:i64,f1:String,f2:bool}\n");
        wire::decode(
            "ComponentArgs",
            &fields(&[
                ("tenant", Type::Int),
                ("component", Type::Text),
                ("enabled", Type::Bool),
            ]),
            program,
            text,
        );
    }
    text.push_str("fn tenant_command(name:&str,input:&str,settings:&Settings)->Result<String,String>{wire::task_result(dever_runtime::task::run(database_needs_io(&settings), dever_runtime::task::DEFAULT_CAPACITY,async |scope|{let database=open_database(settings,scope,false).await.map_err(|e|e.to_string())?;match name{\"dever.tenant.migrate\"=>{let args:TenantArgs=wire::decode(input,true,false)?;database.storage.migrate_tenant(scope,args.f0).await.map_err(|e|e.to_string())?;},");
    if program.protected_http() {
        text.push_str("\"dever.tenant.component\"=>{let args:ComponentArgs=wire::decode(input,true,false)?;database.storage.component(scope,args.f0,&args.f1,args.f2).await.map_err(|e|e.to_string())?;},");
    }
    text.push_str("_=>unreachable!()};wire::response(&())}).map_err(|e|e.to_string())?)}\n");
}
