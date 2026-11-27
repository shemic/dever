//! multipart 的文件不参与 Serde；标量继续复用同一具名字段 codec。
use super::*;
use crate::compiler::emit::AppendCode;

pub(in crate::compiler::emit::application) fn arguments(
    signature: &Signature,
    program: &Program,
    text: &mut String,
) {
    let fields = signature
        .inputs
        .iter()
        .filter(|f| f.kind != Type::Upload)
        .cloned()
        .collect::<Vec<_>>();
    let name = format!("Fields_{}", symbol(&signature.name));
    text.append_code(format_args!("struct {name}{{\n"));
    for (i, field) in fields.iter().enumerate() {
        text.append_code(format_args!(
            "f{i}:{},\n",
            types::name(&field.kind, Storage::Owned, program)
        ));
    }
    text.push_str("}\n");
    wire::decode(&name, &fields, program, text);
}

pub(super) fn decode(entry: &HttpEntry, program: &Program, text: &mut String) {
    let signature = &program.functions[entry.function].signature;
    let name = symbol(&signature.name);
    let file = signature
        .inputs
        .iter()
        .find(|f| f.kind == Type::Upload)
        .unwrap();
    let fields = signature
        .inputs
        .iter()
        .filter(|f| f.kind != Type::Upload)
        .map(|f| f.name.as_str())
        .collect::<Vec<_>>();
    let tenant = if entry.access == HttpAccess::Public {
        "None"
    } else {
        "identity.tenant()"
    };
    text.append_code(format_args!("let multipart=dever_runtime::upload::read(&request,body,settings.api.http.upload.as_ref().unwrap(),{tenant},{:?},&{fields:?},task_scope).await?;let fields:Fields_{name}=multipart.fields()?;let args=Args_{name}{{",file.name));
    let mut scalar = 0;
    for (i, field) in signature.inputs.iter().enumerate() {
        if field.kind == Type::Upload {
            text.append_code(format_args!("f{i}:multipart.upload,"));
        } else {
            text.append_code(format_args!("f{i}:fields.f{scalar},"));
            scalar += 1;
        }
    }
    text.push_str("};");
}
