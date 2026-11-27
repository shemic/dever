//! Rust 名称来自源符号身份，调整加载顺序或函数体不改变名称。

use super::*;
use crate::compiler::emit::AppendCode;

pub(super) fn number(value: numeric::Number, text: &mut String) {
    use numeric::Number;
    match value {
        Number::Int(value) => text.append_code(format_args!("{value}i64")),
        Number::Float(value) => text.append_code(format_args!("{value:?}f64")),
        Number::Decimal(value) => {
            let bytes = u128::from_ne_bytes(value.to_ne_bytes()).to_be_bytes();
            text.append_code(format_args!(
                "const {{ Decimal::from_be_bytes({bytes:?}) }}"
            ));
        }
    }
}

pub(super) fn name(kind: &Type, storage: Storage, program: &Program) -> String {
    if storage == Storage::Borrowed && !ownership::copy(kind, program) {
        return match kind {
            Type::Text => "&str".into(),
            Type::List(inner) => format!("&[{}]", name(inner, Storage::Owned, program)),
            Type::Optional(inner) => format!("Option<{}>", name(inner, Storage::Borrowed, program)),
            _ => format!("&{}", name(kind, Storage::Owned, program)),
        };
    }
    match kind {
        Type::Unit | Type::Null => "()".into(),
        Type::Never => "!".into(),
        Type::ApiError => "ApiError".into(),
        Type::DateTime => "dever_runtime::value::calendar::DateTime".into(),
        Type::Date => "dever_runtime::value::calendar::Date".into(),
        Type::Time => "dever_runtime::value::calendar::Time".into(),
        Type::Duration => "dever_runtime::value::calendar::Duration".into(),
        Type::Bool => "bool".into(),
        Type::Int => "i64".into(),
        Type::Float => "f64".into(),
        Type::Decimal => "Decimal".into(),
        Type::Text => "String".into(),
        Type::Bytes => "dever_runtime::Bytes".into(),
        Type::Secret => "dever_runtime::value::secret::Secret".into(),
        Type::Upload => "dever_runtime::upload::Upload".into(),
        Type::File => "dever_runtime::io::File".into(),
        Type::Socket => "dever_runtime::net::Socket".into(),
        Type::Listener => "dever_runtime::net::Listener".into(),
        Type::ClientTls => "dever_runtime::tls::ClientTls".into(),
        Type::ServerTls => "dever_runtime::tls::ServerTls".into(),
        Type::HttpClient => "dever_runtime::http::HttpClient".into(),
        Type::HttpReply => "dever_runtime::http::HttpReply".into(),
        Type::WebSocket => "dever_runtime::http::websocket::WebSocket".into(),
        Type::Json => "dever_runtime::wire::json::Json".into(),
        Type::Uuid => "dever_runtime::value::uuid::Uuid".into(),
        Type::Id => "dever_runtime::value::Id".into(),
        Type::ModelId(source) => format!("dever_runtime::database::Id<{source}>"),
        Type::Optional(inner) => format!("Option<{}>", name(inner, Storage::Owned, program)),
        Type::List(inner) => format!("Vec<{}>", name(inner, Storage::Owned, program)),
        Type::Channel(inner) => format!(
            "dever_runtime::channel::Channel<{}>",
            name(inner, Storage::Owned, program)
        ),
        Type::Stream(inner) => format!(
            "dever_runtime::io::stream::Stream<{}>",
            name(inner, Storage::Owned, program)
        ),
        Type::AsyncStream(inner) => format!(
            "dever_runtime::stream::AsyncStream<{}{}>",
            name(inner, Storage::Owned, program),
            if matches!(inner.as_ref(), Type::Named(index) if program.definitions[*index].model.is_some())
            {
                ",dever_runtime::database::Error"
            } else {
                ""
            }
        ),
        Type::Map(key, value) => format!(
            "Map<{}, {}>",
            name(key, Storage::Owned, program),
            name(value, Storage::Owned, program)
        ),
        Type::MapEntry(key, value) => format!(
            "dever_runtime::collection::MapEntry<{}, {}>",
            name(key, Storage::Owned, program),
            name(value, Storage::Owned, program)
        ),
        Type::Named(index) => symbol(&program.definitions[*index].name),
        Type::Group(_) => format!("dever_runtime::task::Group<'_, {}>", task_error(program)),
        Type::Task(index) => {
            let function = &program.functions[*index];
            let output = output(function, program);
            let output = if function.failures.is_empty() {
                output
            } else {
                format!("Result<{output}, Failure>")
            };
            format!("dever_runtime::task::Task<{output}>")
        }
        Type::Outputs(index) => {
            format!("Out_{}", symbol(&program.functions[*index].signature.name))
        }
    }
}

pub(super) fn output(function: &Function, program: &Program) -> String {
    match function.signature.outputs.as_slice() {
        [] => "()".into(),
        [field] => name(&field.kind, Storage::Owned, program),
        _ => format!("Out_{}", symbol(&function.signature.name)),
    }
}

pub(super) fn variant(program: &Program, definition: usize, index: usize) -> String {
    let Shape::Choice(variants) = &program.definitions[definition].shape else {
        unreachable!()
    };
    format!(
        "{}::{}",
        symbol(&program.definitions[definition].name),
        variants[index].name
    )
}

// 标准 HTTP 记录直接使用运行库类型，避免生成第二套结构及逐项头部转换。
fn http_record(name: &str) -> Option<&str> {
    if name == "dever.websocket.app.Message" {
        return Some("websocket::Message");
    }
    if name == "dever.sse.app.Event" {
        return Some("Event");
    }
    match name.strip_prefix("dever.http.app.")? {
        name @ ("Header" | "Request" | "Response" | "StreamRequest" | "StreamResponse") => {
            Some(name)
        }
        _ => None,
    }
}

pub(super) fn field(kind: &Type, index: usize, program: &Program) -> String {
    if *kind == Type::Upload {
        return ["filename", "content_type", "size"][index].into();
    }
    if let Type::Named(definition) = kind {
        let definition = &program.definitions[*definition];
        if http_record(&definition.name).is_some() {
            let Shape::Record(fields) = &definition.shape else {
                unreachable!()
            };
            return fields[index].name.clone();
        }
    }
    format!("f{index}")
}

pub(super) fn declarations(program: &Program, text: &mut String) {
    for (index, definition) in program.definitions.iter().enumerate() {
        if let Some(native) = http_record(&definition.name) {
            text.append_code(format_args!(
                "type {} = dever_runtime::http::{native}",
                symbol(&definition.name)
            ));
            if matches!(native, "StreamRequest" | "StreamResponse") {
                let Shape::Record(fields) = &definition.shape else {
                    unreachable!()
                };
                let Type::AsyncStream(event) = &fields.last().unwrap().kind else {
                    unreachable!()
                };
                text.append_code(format_args!("<{}>", name(event, Storage::Owned, program)));
            }
            text.push_str(";\n");
            continue;
        }
        if definition.name == "dever.json.app.value.Value" {
            text.append_code(format_args!(
                "type {} = dever_runtime::wire::document::Value;\n",
                symbol(&definition.name)
            ));
            continue;
        }
        let copy = ownership::copy(&Type::Named(index), program);
        text.append_code(format_args!(
            "#[derive(Clone, Debug{}{})]\n",
            if !program.comparable(&Type::Named(index)) {
                ""
            } else {
                ", PartialEq"
            },
            if copy { ", Copy, Eq, Hash" } else { "" }
        ));
        match &definition.shape {
            Shape::Record(fields) => {
                text.append_code(format_args!("pub struct {} {{\n", symbol(&definition.name)));
                for (index, field) in fields.iter().enumerate() {
                    text.append_code(format_args!(
                        "pub f{index}: {},\n",
                        name(&field.kind, Storage::Owned, program)
                    ));
                }
            }
            Shape::Choice(variants) => {
                text.append_code(format_args!("pub enum {} {{\n", symbol(&definition.name)));
                for variant in variants {
                    text.append_code(format_args!("{}", variant.name));
                    if !variant.fields.is_empty() {
                        text.append_code(format_args!(
                            "({})",
                            variant
                                .fields
                                .iter()
                                .map(|field| {
                                    let kind = name(&field.kind, Storage::Owned, program);
                                    if definition.related {
                                        format!("Box<{kind}>")
                                    } else {
                                        kind
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    text.push_str(",\n");
                }
            }
        }
        text.push_str("}\n");
    }
    for (index, function) in program.functions.iter().enumerate() {
        if function.signature.outputs.len() > 1 {
            text.append_code(format_args!(
                "#[derive(Clone, Debug{}{})]\npub struct Out_{} {{\n",
                if !program.comparable(&Type::Outputs(index)) {
                    ""
                } else {
                    ", PartialEq"
                },
                if ownership::copy(&Type::Outputs(index), program) {
                    ", Copy"
                } else {
                    ""
                },
                symbol(&function.signature.name)
            ));
            for (index, field) in function.signature.outputs.iter().enumerate() {
                text.append_code(format_args!(
                    "pub f{index}: {},\n",
                    name(&field.kind, Storage::Owned, program)
                ));
            }
            text.push_str("}\n");
        }
    }
    let fallible = program.database_operations()
        || program
            .functions
            .iter()
            .any(|function| !function.failures.is_empty());
    if fallible
        || program.functions.iter().any(|function| {
            function
                .locals
                .iter()
                .any(|field| field.kind == Type::ApiError)
        })
    {
        text.push_str("#[derive(Clone, Copy, Debug, PartialEq)]\npub enum ApiError { Invalid, Unauthorized, Forbidden, NotFound, Conflict, TooManyRequests }\n");
    }
    if fallible {
        let definitions = program
            .functions
            .iter()
            .flat_map(|function| &function.failures)
            .filter_map(|failure| match failure {
                Failure::Choice(index, _) => Some(*index),
                _ => None,
            })
            .chain(
                program
                    .definitions
                    .iter()
                    .enumerate()
                    .filter_map(|(index, d)| {
                        (program.database_operations() && d.name == "dever.database.app.Error")
                            .then_some(index)
                    }),
            )
            .collect::<std::collections::BTreeSet<_>>();
        let comparable = definitions
            .iter()
            .all(|index| program.comparable(&Type::Named(*index)));
        text.append_code(format_args!(
            "#[derive(Clone, Debug{})]\npub enum Failure {{ Api(ApiError),\n",
            if comparable { ", PartialEq" } else { "" }
        ));
        for index in definitions {
            text.append_code(format_args!(
                "{}({}),\n",
                symbol(&program.definitions[index].name),
                symbol(&program.definitions[index].name)
            ));
        }
        text.push_str("}\n");
    }
}

pub(super) fn task_error(program: &Program) -> &'static str {
    if program
        .functions
        .iter()
        .any(|function| !function.failures.is_empty())
    {
        "Failure"
    } else {
        "std::convert::Infallible"
    }
}

// 入口只记录名义错误身份，载荷继续留在类型化业务路径中。
pub(super) fn failure_names<'a>(
    failures: impl IntoIterator<Item = &'a Failure>,
    program: &Program,
    text: &mut String,
) {
    for error in failures {
        match error {
            Failure::Api(error) => text.append_code(format_args!(
                "Failure::Api(ApiError::{error:?}) => {:?},",
                format!("{error:?}")
            )),
            Failure::Choice(index, variant) => {
                // 业务载荷可能含敏感值；日志只打印名义错误身份。
                let name = symbol(&program.definitions[*index].name);
                let Shape::Choice(variants) = &program.definitions[*index].shape else {
                    unreachable!()
                };
                let variant = &variants[*variant];
                text.append_code(format_args!(
                    "Failure::{name}({name}::{}{}) => {:?},",
                    variant.name,
                    if variant.fields.is_empty() {
                        ""
                    } else {
                        "(..)"
                    },
                    format!("{}.{}", program.definitions[*index].name, variant.name)
                ));
            }
        }
    }
}
