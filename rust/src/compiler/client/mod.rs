//! 客户端只消费已检查的 HTTP 合同；数值精度转换留在协议边界，不重复业务约束。
use crate::compiler::{emit::symbol, model::*};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fmt::Write};

pub fn typescript(program: &Program) -> String {
    let mut text = String::from(include_str!("wire.ts"));
    let mut pending = BTreeSet::new();
    let mut methods = String::new();
    for entry in &program.http {
        let signature = &program.functions[entry.function].signature;
        let mut inputs = signature.inputs.clone();
        let detail = entry.rest.as_ref().is_some_and(|r| r.detail);
        if let Some(rest) = &entry.rest {
            if entry.method == "GET" && !detail {
                for field in &mut inputs {
                    field.kind = Type::Optional(Box::new(field.kind.clone()));
                }
            }
            if let Some((field, _)) = rest.search {
                let mut field = program.definitions[rest.record].columns()[field].clone();
                field.kind = Type::Optional(Box::new(field.kind));
                inputs.push(field);
            }
        }
        let input = fields(&inputs, true, program, &mut pending);
        let (output, schema) = if let Some(rest) = &entry.rest {
            if entry.method == "DELETE" {
                ("null".into(), json!("value"))
            } else if entry.method == "GET" && !detail {
                let row = kind(&Type::Named(rest.record), false, program, &mut pending);
                (
                    format!("{{ items: {row}[]; page: Int; size: Int; total: Int; pages: Int }}"),
                    json!({"items":[rest.record],"page":"int","size":"int","total":"int","pages":"int"}),
                )
            } else {
                (
                    kind(&Type::Named(rest.record), false, program, &mut pending),
                    json!(rest.record),
                )
            }
        } else {
            match signature.outputs.as_slice() {
                [] => ("null".into(), json!("value")),
                [field] => (
                    kind(&field.kind, false, program, &mut pending),
                    codec(&field.kind),
                ),
                outputs => (
                    fields(outputs, false, program, &mut pending),
                    record(outputs),
                ),
            }
        };
        let name = format!(
            "{} {}{}",
            entry.method,
            entry.path,
            if detail { "/{id}" } else { "" }
        );
        let id = if detail {
            json!(inputs[0].name)
        } else {
            Value::Null
        };
        let upload = signature
            .inputs
            .iter()
            .find(|f| f.kind == Type::Upload)
            .map(|f| f.name.as_str());
        let upload = serde_json::to_string(&upload).unwrap();
        writeln!(methods, "    {name:?}: (input: {input}, options?: Options): Promise<{output}> => request({:?}, {:?}, input, {schema}, {id}, {upload}, options) as Promise<{output}>,", entry.method, entry.path).unwrap();
    }
    let mut seen = BTreeSet::new();
    let mut codecs = serde_json::Map::new();
    while let Some(index) = pending.pop_first() {
        if !seen.insert(index) {
            continue;
        }
        let definition = &program.definitions[index];
        let name = symbol(&definition.name);
        match &definition.shape {
            Shape::Record(values) => {
                for input in [false, true] {
                    let body = fields(values, input, program, &mut pending);
                    writeln!(
                        text,
                        "export type {}{name} = {body};",
                        if input { "Input_" } else { "" }
                    )
                    .unwrap();
                }
                codecs.insert(index.to_string(), record(values));
            }
            Shape::Choice(variants) => {
                let variants = variants
                    .iter()
                    .map(|v| format!("{:?}", v.name))
                    .collect::<Vec<_>>()
                    .join(" | ");
                writeln!(
                    text,
                    "export type {name} = {variants};\nexport type Input_{name} = {name};"
                )
                .unwrap();
                codecs.insert(index.to_string(), json!("value"));
            }
        }
    }
    writeln!(
        text,
        "const types: Record<number, Schema> = {};",
        Value::Object(codecs)
    )
    .unwrap();
    text.push_str("export function createClient(base: string, defaults: Options = {}) {\n  const request = requester(base, defaults);\n  return {\n");
    text.push_str(&methods);
    text.push_str("  };\n}\n");
    text
}

fn fields(
    values: &[Field],
    input: bool,
    program: &Program,
    pending: &mut BTreeSet<usize>,
) -> String {
    let values = values
        .iter()
        .filter(|f| !f.private)
        .map(|field| {
            let optional = input
                && (matches!(field.kind, Type::Optional(_))
                    || field.model.as_ref().is_some_and(|m| m.default.is_some()));
            format!(
                "{:?}{}: {}",
                field.name,
                if optional { "?" } else { "" },
                kind(&field.kind, input, program, pending)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    format!("{{ {values} }}")
}

fn kind(value: &Type, input: bool, program: &Program, pending: &mut BTreeSet<usize>) -> String {
    match value {
        Type::Upload => "Blob".into(),
        Type::Bool => "boolean".into(),
        Type::Int | Type::Id | Type::ModelId(_) | Type::Duration => "Int".into(),
        Type::Float => "number".into(),
        Type::Json => "Json".into(),
        Type::Text
        | Type::Secret
        | Type::Decimal
        | Type::Uuid
        | Type::DateTime
        | Type::Date
        | Type::Time => "string".into(),
        Type::Optional(inner) => format!("({} | null)", kind(inner, input, program, pending)),
        Type::List(inner) => format!("Array<{}>", kind(inner, input, program, pending)),
        Type::Named(index) => {
            pending.insert(*index);
            format!(
                "{}{}",
                if input { "Input_" } else { "" },
                symbol(&program.definitions[*index].name)
            )
        }
        _ => unreachable!("checked HTTP wire type"),
    }
}

fn record(fields: &[Field]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter(|f| !f.private)
            .map(|f| (f.name.clone(), codec(&f.kind)))
            .collect(),
    )
}

fn codec(kind: &Type) -> Value {
    match kind {
        Type::Int | Type::Id | Type::ModelId(_) | Type::Duration => json!("int"),
        Type::Float => json!("float"),
        Type::Optional(inner) => codec(inner),
        Type::List(inner) => json!([codec(inner)]),
        Type::Named(index) => json!(index),
        _ => json!("value"),
    }
}
