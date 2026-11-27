//! 仅含不透明 Json 的结构使用原文写出；普通字段继续复用 Serde。

use super::*;
use crate::compiler::check::wire::dynamic;
use crate::compiler::emit::AppendCode;

pub(in crate::compiler::emit) fn value(
    kind: &Type,
    source: &str,
    program: &Program,
    text: &mut String,
) {
    if !dynamic(kind, &program.definitions) {
        text.append_code(format_args!("output.value(&({source}))"));
        return;
    }
    match kind {
        Type::Json => text.append_code(format_args!("output.json({source})")),
        Type::Named(index) => text.append_code(format_args!(
            "encode_json_{}(output, {source})",
            symbol(&program.definitions[*index].name)
        )),
        Type::Optional(inner) => {
            text.append_code(format_args!("match ({source}).as_ref() {{ Some(item) => "));
            value(inner, "item", program, text);
            text.push_str(", None => output.value(&()) }");
        }
        Type::List(inner) => {
            text.append_code(format_args!("output.array(|output| {{ for (index, item) in ({source}).iter().enumerate() {{ output.element(index == 0, |output| "));
            value(inner, "item", program, text);
            text.push_str(")?; } Ok(()) })");
        }
        _ => unreachable!("checked dynamic JSON type"),
    }
}

pub(super) fn record(name: &str, fields: &[Field], program: &Program, text: &mut String) {
    text.append_code(format_args!("fn encode_json_{name}(output: &mut dever_runtime::wire::json::Writer, value: &{name}) -> Result<(), String> {{ output.object(|output| {{\n"));
    for (index, field) in fields.iter().enumerate() {
        text.append_code(format_args!(
            "output.field({:?}, {}, |output| ",
            field.name,
            index == 0
        ));
        value(&field.kind, &format!("&value.f{index}"), program, text);
        text.push_str(")?;\n");
    }
    text.push_str("Ok(()) }) }\n");
}

pub(super) fn response_value(fields: &[Field], name: &str, program: &Program, text: &mut String) {
    text.push_str("|output| ");
    if let [field] = fields {
        value(&field.kind, "&value", program, text);
    } else {
        text.append_code(format_args!("encode_json_Out_{name}(output, &value)"));
    }
}
