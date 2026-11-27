//! CMD 解码后直接调用已检查函数；协议与故障隔离只在入口承担。

mod http;
mod job;
pub(super) mod json;
mod settings;
mod tenant;
pub(super) mod wire;
use super::*;
use crate::compiler::emit::AppendCode;
use std::collections::BTreeSet;

// 编译期效果决定网络/进程驱动；仅数据库入口由已解码的实际后端决定。
fn runtime_io(program: &Program, effects: Effects) -> &'static str {
    let job_io = program.testing
        && program.jobs.iter().any(|job| {
            let function = program
                .functions
                .iter()
                .find(|f| f.signature.name == job.target)
                .unwrap();
            function.effects.network || function.effects.process
        });
    if effects.network || effects.process || job_io {
        "true"
    } else if effects.database {
        "database_needs_io(&settings)"
    } else {
        "false"
    }
}

pub(super) use wire::Codecs;

pub fn standalone(program: &Program, entry: &str) -> Result<String, String> {
    standalone_entry(program, entry, false)
}
pub fn test_entry(
    program: &Program,
    decisions: &[Ownership],
    entry: &str,
) -> Result<String, String> {
    let mut text = standalone_entry(program, entry, true)?;
    job::handler(program, decisions, &mut text);
    job::testing(program, &mut text);
    Ok(text)
}
fn standalone_entry(program: &Program, entry: &str, testing: bool) -> Result<String, String> {
    let name = if entry.contains('.') {
        entry.to_owned()
    } else {
        format!("main.main.app.{entry}")
    };
    let function = program
        .functions
        .iter()
        .find(|function| function.signature.name == name && function.signature.inputs.is_empty())
        .ok_or_else(|| format!("no zero-input entry {entry}"))?;
    if function.effects.identity || function.effects.session || function.effects.request {
        return Err("standalone entry cannot read an HTTP identity or request context".into());
    }
    if function
        .signature
        .outputs
        .iter()
        .any(|field| program.sensitive(&field.kind))
    {
        return Err("Secret cannot be printed by an entry".into());
    }
    let mut text =
        String::from("fn main() -> std::process::ExitCode { dever_runtime::wire::run(|| {");
    if testing {
        text.push_str("dever_runtime::value::calendar::testing::start()?;");
    }
    if program.has_config() {
        text.push_str("let mut args = std::env::args().skip(1).peekable(); let path = wire::setting::path(&mut args)?; if args.next().is_some() { return Err(\"unexpected entry argument\".into()); } let settings = load_settings(&path)?;");
    }
    text.push_str("let value = ");
    if function.effects.scope() {
        text.append_code(format_args!("dever_runtime::wire::task_result(dever_runtime::task::run({}, dever_runtime::task::DEFAULT_CAPACITY, async |task_scope| {{ let value = ", runtime_io(program, function.effects)));
    } else if function.effects.suspends {
        text.append_code(format_args!(
            "dever_runtime::task::execute({}, async {{ ",
            runtime_io(program, function.effects)
        ));
    }
    if function.effects.database {
        text.append_code(format_args!("{{ let database = open_database(&settings,task_scope,{testing}).await.map_err(|error|error.to_string())?; let mut db_context = dever_runtime::database::Context::default(); "));
    }
    text.append_code(format_args!(
        "{}({}{}{})",
        symbol(&name),
        if function.effects.scope() {
            "task_scope,"
        } else {
            ""
        },
        if function.effects.database {
            "&database, &mut db_context,"
        } else {
            ""
        },
        if function.uses_settings {
            "&settings"
        } else {
            ""
        }
    ));
    if function.effects.database {
        text.push_str(".await }");
    }
    entry_end(function, program, &mut text, false);
    text.push_str("; Ok(format!(\"{value:?}\")) }) }\n");
    Ok(text)
}

pub fn emit(program: &Program, decisions: &[Ownership]) -> String {
    emit_with_web(program, decisions, false)
}

pub(crate) fn emit_with_web(program: &Program, decisions: &[Ownership], web: bool) -> String {
    let mut text = String::new();
    let targets = program
        .commands
        .iter()
        .map(|command| command.function)
        .chain(program.http.iter().flat_map(HttpEntry::functions))
        .collect::<BTreeSet<_>>();
    let protected_components: BTreeSet<_> = program
        .http
        .iter()
        .filter(|entry| entry.access == HttpAccess::Protected)
        .map(|entry| entry.component.as_str())
        .collect();
    for &target in &targets {
        let function = &program.functions[target];
        let name = symbol(&function.signature.name);
        wire::arguments(&function.signature, program, &mut text);
        if function
            .signature
            .inputs
            .iter()
            .any(|f| f.kind == Type::Upload)
        {
            http::multipart::arguments(&function.signature, program, &mut text);
        } else if let Some(entry) = program
            .http
            .iter()
            .find(|e| e.function == target && e.rest.is_some())
        {
            http::rest::arguments(entry, program, &mut text);
        } else if !program.http.iter().any(|e| {
            e.rest
                .as_ref()
                .is_some_and(|r| r.search.is_some_and(|(_, f)| f == target))
        }) {
            wire::decode(
                &format!("Args_{name}"),
                &function.signature.inputs,
                program,
                &mut text,
            );
        }
        let dynamic_output =
            function.signature.outputs.iter().any(|field| {
                crate::compiler::check::wire::dynamic(&field.kind, &program.definitions)
            });
        if function.signature.outputs.len() > 1 {
            if dynamic_output {
                json::record(
                    &format!("Out_{name}"),
                    &function.signature.outputs,
                    program,
                    &mut text,
                );
            } else {
                wire::encode(
                    &format!("Out_{name}"),
                    &function.signature.outputs,
                    &mut text,
                );
            }
        }
        let Some(command) = program.commands.iter().find(|cmd| cmd.function == target) else {
            continue;
        };
        let sensitive = function
            .signature
            .inputs
            .iter()
            .any(|field| program.sensitive(&field.kind));
        let decode =
            if function.signature.inputs.iter().any(|field| {
                crate::compiler::check::wire::dynamic(&field.kind, &program.definitions)
            }) {
                format!("wire::decode_dynamic(input, {sensitive})")
            } else {
                format!(
                    "wire::decode(input, {}, {sensitive})",
                    crate::compiler::check::wire::shallow(&function.signature.inputs, program)
                )
            };
        let context = if function.uses_settings || function.effects.database {
            ", settings: &Settings"
        } else {
            ""
        };
        let transaction = if function.effects.database_write {
            ", transaction: bool"
        } else {
            ""
        };
        let tenant = if command.tenant_components.is_some() {
            ", tenant: Option<i64>"
        } else {
            ""
        };
        text.append_code(format_args!("fn cmd_{name}(input: &str{context}{transaction}{tenant}) -> Result<String, String> {{ let args: Args_{name} = {decode}?; let value = "));
        if function.effects.scope() {
            text.append_code(format_args!("dever_runtime::wire::task_result(dever_runtime::task::run({}, dever_runtime::task::DEFAULT_CAPACITY, async |task_scope| {{ let value = ", runtime_io(program, function.effects)));
        } else if function.effects.suspends {
            text.append_code(format_args!(
                "dever_runtime::task::execute({}, async {{ ",
                runtime_io(program, function.effects)
            ));
        }
        if function.effects.database {
            let mutable = if command.tenant_components.is_some() {
                "mut "
            } else {
                ""
            };
            text.append_code(format_args!("{{ let {mutable}database = open_database(settings,task_scope,false).await.map_err(|error| error.to_string())?; "));
            if let Some(components) = &command.tenant_components {
                tenant::select_command(
                    components,
                    &protected_components,
                    !program.jobs.is_empty(),
                    &mut text,
                );
            }
            text.push_str("let mut db_context = dever_runtime::database::Context::default(); ");
        }
        if function.effects.database_write {
            text.push_str(
                "let owner=if transaction {db_context.enter()} else {false}; let result = ",
            );
        }
        if function.effects.database_write && function.failures.is_empty() {
            text.push_str("Ok::<_,Failure>(");
        }
        text.append_code(format_args!("{name}(\n"));
        if function.effects.scope() {
            text.push_str("task_scope,");
        }
        if function.effects.database {
            text.push_str("&database, &mut db_context,");
        }
        if function.uses_settings {
            text.push_str("settings,");
        }
        arguments(function, &decisions[target], &mut text);
        text.push(')');
        if function.effects.database_write {
            text.push_str(".await");
            if function.failures.is_empty() {
                text.push(')');
            }
            text.push_str("; if transaction { finish_database(&mut db_context,task_scope,owner,result).await } else { result } }");
        } else if function.effects.database {
            text.push_str(".await }");
        }
        entry_end(
            function,
            program,
            &mut text,
            function.effects.database_write,
        );
        text.push_str(";\n");
        for (index, field) in function.signature.outputs.iter().enumerate() {
            wire::finite(
                &field.kind,
                &if function.signature.outputs.len() == 1 {
                    "value".into()
                } else {
                    format!("value.f{index}")
                },
                program,
                &mut text,
            );
        }
        if dynamic_output {
            text.push_str("wire::json::response_text(");
            json::response_value(&function.signature.outputs, &name, program, &mut text);
            text.push(')');
        } else {
            text.push_str("wire::response(&value)");
        }
        text.push_str(" }\n");
    }
    tenant::emit(program, web, &mut text);
    job::emit(program, decisions, &mut text);
    http::emit(program, decisions, web, &mut text);
    dispatch(program, web, &mut text);
    text
}

fn dispatch(program: &Program, web: bool, text: &mut String) {
    text.push_str("fn application() -> Result<String, String> { let mut args = std::env::args().skip(1).peekable();");
    if program.has_config() || web {
        text.push_str(
            "let path = wire::setting::path(&mut args)?; let settings = load_settings(&path)?;",
        );
    }
    if !program.http.is_empty() || !program.jobs.is_empty() || web {
        let mode = if program.http.is_empty() && !web {
            "worker"
        } else if program.jobs.is_empty() {
            "api"
        } else {
            "all"
        };
        text.append_code(format_args!(
            "let name=args.next().unwrap_or_else(||{mode:?}.to_owned());\n"
        ));
    } else {
        text.push_str("let name = args.next().ok_or(\"expected a command name\")?;");
    }
    let database_setup = program.database_setup(web);
    if database_setup {
        text.push_str("if name == \"migrate\" { if args.next().is_some() { return Err(\"migrate takes no arguments\".into()); } return dever_runtime::wire::task_result(dever_runtime::task::run(database_needs_io(&settings), dever_runtime::task::DEFAULT_CAPACITY, async |scope| { open_database(&settings,scope,true).await.map_err(|error|error.to_string())?; Ok::<_,String>(String::from(\"database migrated\")) }).map_err(|error|error.to_string())?); }");
    }
    if !program.jobs.is_empty() {
        text.push_str("if name==\"worker\" { if args.next().is_some() {return Err(\"worker takes no arguments\".into());} return run_workers(settings); }");
    }
    if !program.http.is_empty() || web {
        if program.jobs.is_empty() {
            text.push_str("if name==\"api\" {if args.next().is_some(){return Err(\"api takes no arguments\".into());} return run_api(settings);}");
        } else {
            text.push_str("if name==\"api\"||name==\"all\" {if args.next().is_some(){return Err(\"service mode takes no arguments\".into());} return run_api(settings,name==\"all\");}");
        }
    }
    let tenant_commands = program
        .commands
        .iter()
        .any(|cmd| cmd.tenant_components.is_some());
    if tenant_commands {
        text.push_str("let (name,tenant)=if name==\"--tenant\"{let id=args.next().ok_or(\"--tenant requires an internal id\")?.parse::<i64>().map_err(|_|\"--tenant requires a positive internal id\")?;(args.next().ok_or(\"--tenant requires a CMD name\")?,Some(id))}else{(name,None)};");
    }
    text.push_str("let input = args.next().ok_or(\"missing command JSON object\")?; if args.next().is_some() { return Err(\"expected exactly one command JSON object\".into()); }");
    text.push_str(if tenant_commands {
        "match (name.as_str(),tenant) {\n"
    } else {
        "match name.as_str() {\n"
    });
    let pattern = |name: &str, tenant: bool| {
        if tenant_commands {
            let id = if tenant { "tenant" } else { "None" };
            format!("({name:?},{id})")
        } else {
            format!("{name:?}")
        }
    };
    if database_setup {
        text.append_code(format_args!(
            "{}=>tenant_command(&name,&input,&settings),",
            pattern("dever.tenant.migrate", false)
        ));
    }
    if program.protected_http() {
        text.append_code(format_args!(
            "{}=>tenant_command(&name,&input,&settings),",
            pattern("dever.tenant.component", false)
        ));
        text.append_code(format_args!(
            "{}=>authorization_owner(&input,&settings),",
            pattern("dever.auth.owner", false)
        ));
    }
    for command in &program.commands {
        let tenant = command.tenant_components.is_some();
        text.append_code(format_args!(
            "{} => cmd_{}(&input{}{}{}),\n",
            pattern(&command.name, tenant),
            symbol(&program.functions[command.function].signature.name),
            if program.functions[command.function].uses_settings
                || program.functions[command.function].effects.database
            {
                ", &settings"
            } else {
                ""
            },
            if program.functions[command.function].effects.database_write {
                if command.long { ", false" } else { ", true" }
            } else {
                ""
            },
            if tenant { ", tenant" } else { "" }
        ));
    }
    if tenant_commands {
        text.push_str("(_,Some(_)) => Err(format!(\"CMD '{name}' does not accept --tenant\")),");
    }
    text.push_str("_ => Err(format!(\"unknown command '{name}'\")) } }\nfn main() -> std::process::ExitCode { wire::run(application) }\n");
}

fn entry_end(function: &Function, program: &Program, text: &mut String, transaction: bool) {
    if function.effects.scope() {
        if !function.effects.database {
            text.push_str(".await");
        }
        failure(function, program, text, transaction);
        let error = if function.failures.is_empty() && !function.effects.database {
            "std::convert::Infallible"
        } else {
            "String"
        };
        text.append_code(format_args!(
            "; Ok::<_, {error}>(value) }}).map_err(|error| error.to_string())?)?"
        ));
    } else {
        if function.effects.suspends {
            text.push_str(".await }).map_err(|error| error.to_string())?");
        }
        failure(function, program, text, transaction);
    }
}

fn failure(function: &Function, program: &Program, text: &mut String, transaction: bool) {
    let mut failures = function.failures.clone();
    if transaction {
        let index = program
            .definitions
            .iter()
            .position(|d| d.name == "dever.database.app.Error")
            .unwrap();
        let Shape::Choice(variants) = &program.definitions[index].shape else {
            unreachable!()
        };
        failures.extend((0..variants.len()).map(|variant| Failure::Choice(index, variant)));
    }
    if !failures.is_empty() {
        text.push_str(".map_err(|error| match error {");
        types::failure_names(&failures, program, text);
        text.push_str(
            "_ => unreachable!(\"checked command failure set\") }).map_err(str::to_owned)?",
        );
    }
}

fn arguments(function: &Function, decision: &Ownership, text: &mut String) {
    for (i, field) in function.signature.inputs.iter().enumerate() {
        if decision.parameters[i] == Storage::Owned {
            text.append_code(format_args!("args.f{i},"));
        } else if let Type::Optional(inner) = &field.kind {
            text.append_code(format_args!(
                "args.f{i}.{}(),",
                if matches!(inner.as_ref(), Type::Text | Type::List(_)) {
                    "as_deref"
                } else {
                    "as_ref"
                }
            ));
        } else {
            text.append_code(format_args!("&args.f{i},"));
        }
    }
}
