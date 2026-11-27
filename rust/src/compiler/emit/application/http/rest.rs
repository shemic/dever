//! REST 只增加路径、输入缺省与公开字段投影；数据库函数由普通生成器输出。
use super::*;
use crate::compiler::emit::AppendCode;

pub(in crate::compiler::emit::application) fn arguments(
    entry: &HttpEntry,
    program: &Program,
    text: &mut String,
) {
    let rest = entry.rest.as_ref().unwrap();
    let function = &program.functions[entry.function];
    let name = symbol(&function.signature.name);
    let mut fields = function.signature.inputs[usize::from(rest.detail)..].to_vec();
    if entry.method == "GET" && !rest.detail {
        for field in &mut fields {
            field.kind = Type::Optional(Box::new(field.kind.clone()));
        }
    }
    if let Some((position, _)) = rest.search {
        let Shape::Record(model) = &program.definitions[rest.record].shape else {
            unreachable!()
        };
        let mut field = model[position].clone();
        field.kind = Type::Optional(Box::new(field.kind));
        field.range = None;
        field.model = None;
        fields.push(field);
    }
    text.append_code(format_args!("struct RestArgs_{name} {{\n"));
    for (i, field) in fields.iter().enumerate() {
        text.append_code(format_args!(
            "f{i}:{},\n",
            types::name(&field.kind, Storage::Owned, program)
        ));
    }
    text.push_str("}\n");
    wire::decode(&format!("RestArgs_{name}"), &fields, program, text);
}

pub(super) fn decode(entry: &HttpEntry, program: &Program, text: &mut String) {
    let rest = entry.rest.as_ref().unwrap();
    let function = &program.functions[entry.function];
    let name = symbol(&function.signature.name);
    let fields = &function.signature.inputs[usize::from(rest.detail)..];
    text.append_code(format_args!("let input:RestArgs_{name}="));
    if matches!(entry.method.as_str(), "GET" | "DELETE") {
        text.push_str("api::query(&request)?;");
    } else {
        text.append_code(format_args!(
            "api::json(&request,{},{},false)?;",
            crate::compiler::check::wire::shallow(fields, program),
            fields
                .iter()
                .any(|f| crate::compiler::check::wire::dynamic(&f.kind, &program.definitions))
        ));
    }
    if rest.search.is_some() {
        text.push_str("let rest_search=input.f2;");
    }
    text.append_code(format_args!("let args=Args_{name}{{"));
    if rest.detail {
        let Type::ModelId(source) = function.signature.inputs[0].kind else {
            unreachable!()
        };
        text.append_code(format_args!(
            "f0:dever_runtime::database::Id::<{source}>(id),"
        ));
    }
    if entry.method == "GET" && !rest.detail {
        let model = program.definitions[rest.record].model.as_ref().unwrap();
        let index = program
            .databases()
            .iter()
            .position(|name| *name == model.database)
            .unwrap();
        let storage = if model.global {
            format!("database.storage.global({index})")
        } else {
            format!("database.storage.model({index})?")
        };
        text.append_code(format_args!("f0:input.f0.unwrap_or(1),f1:match input.f1{{Some(size)=>size,None=>{storage}.max_page_size().min(20) as i64}},"));
    } else {
        for i in 0..fields.len() {
            text.append_code(format_args!(
                "f{}:input.f{i},",
                i + usize::from(rest.detail)
            ));
        }
    }
    text.push_str("};");
}

pub(super) fn call(
    entry: &HttpEntry,
    program: &Program,
    decisions: &[Ownership],
    text: &mut String,
) {
    if let Some((_, target)) = entry.rest.as_ref().and_then(|r| r.search) {
        text.append_code(format_args!(
            "if let Some(search)=rest_search{{let args=Args_{}{{f0:args.f0,f1:args.f1,f2:search}};",
            symbol(&program.functions[target].signature.name)
        ));
        invoke(target, program, decisions, text);
        text.push_str("}else{");
        invoke(entry.function, program, decisions, text);
        text.push('}');
    } else {
        invoke(entry.function, program, decisions, text);
    }
}

pub(super) fn outputs(program: &Program, text: &mut String) {
    let records = program
        .http
        .iter()
        .filter_map(|e| e.rest.as_ref().map(|r| r.record))
        .collect::<BTreeSet<_>>();
    for record in records {
        let definition = &program.definitions[record];
        let fields = definition.columns();
        text.append_code(format_args!("fn rest_record_{record}(output:&mut wire::json::Writer,value:&{})->Result<(),String>{{output.object(|output|{{",symbol(&definition.name)));
        for (out, (index, field)) in fields
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.private)
            .enumerate()
        {
            wire::finite(&field.kind, &format!("value.f{index}"), program, text);
            text.append_code(format_args!(
                "output.field({:?},{},|output|",
                field.name,
                out == 0
            ));
            json::value(&field.kind, &format!("&value.f{index}"), program, text);
            text.push_str(")?;");
        }
        text.push_str("Ok(())})}\n");
    }
}

pub(super) fn response(entry: &HttpEntry, _program: &Program, text: &mut String) {
    let rest = entry.rest.as_ref().unwrap();
    if entry.method == "DELETE" {
        text.push_str("wire::json::response_body(|output| output.value(&()))");
        return;
    }
    text.push_str("wire::json::response_body(|output|");
    if entry.method == "GET" && !rest.detail {
        text.append_code(format_args!("output.object(|output|{{output.field(\"items\",true,|output|output.array(|output|{{for (i,item) in value.f0.iter().enumerate(){{output.element(i==0,|output|rest_record_{}(output,item))?;}}Ok(())}}))?;",rest.record));
        for (i, key) in ["page", "size", "total", "pages"].iter().enumerate() {
            text.append_code(format_args!(
                "output.field({key:?},false,|output|output.value(&value.f{}))?;",
                i + 1
            ));
        }
        text.push_str("Ok(())})");
    } else {
        text.append_code(format_args!("rest_record_{}(output,&value)", rest.record));
    }
    text.push(')');
}

pub(super) fn routes(program: &Program, text: &mut String) {
    for (index, entry) in program
        .http
        .iter()
        .enumerate()
        .filter(|(_, e)| e.rest.as_ref().is_some_and(|r| !r.detail) && e.method == "GET")
    {
        let prefix = format!("{}/", entry.path);
        text.append_code(format_args!("(_,path) if (path=={:?}||path.starts_with({prefix:?})) && settings.api.accepts({index},&request)=>{{let detail=path!={:?};let id=if detail{{path.strip_prefix({prefix:?}).unwrap().parse::<i64>().ok().filter(|id|*id>0)}}else{{None}};if detail&&id.is_none(){{Err(ApiFailure::new(404,\"invalid REST id\"))}}else{{match(request.method(),detail){{",entry.path,entry.path));
        for (i, e) in program
            .http
            .iter()
            .enumerate()
            .filter(|(_, e)| e.rest.is_some() && e.path == entry.path)
        {
            let detail = e.rest.as_ref().unwrap().detail;
            text.append_code(format_args!("({:?},{detail})=>api_{i}(request{},&request_scope,&settings,peer,&database{}).await,",
                e.method,
                if program.uses_upload() {",body"} else {""},
                if detail { ",id.unwrap()" } else { "" }));
        }
        text.push_str("_=>Ok(api::method_not_allowed(if detail{\"GET, PUT, DELETE\"}else{\"GET, POST\"}))}}},");
    }
}
