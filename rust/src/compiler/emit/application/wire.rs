//! 具名字段由 Serde 解码，范围在所属字段的唯一解码位置验证。

use super::*;
use crate::compiler::emit::AppendCode;

pub(in crate::compiler::emit) struct Codecs {
    pub web: bool,
    pub decoded: BTreeSet<usize>,
    pub encoded: BTreeSet<usize>,
}

impl Codecs {
    pub fn commands(&mut self, program: &Program) {
        let targets = program
            .commands
            .iter()
            .map(|command| command.function)
            .chain(program.http.iter().flat_map(HttpEntry::functions))
            .collect::<BTreeSet<_>>();

        for job in &program.jobs {
            for input in &job.inputs {
                crate::compiler::check::wire::collect(
                    &input.kind,
                    program,
                    input.span,
                    &mut self.decoded,
                )
                .expect("checked Job payload");
            }
        }
        for target in targets {
            let signature = &program.functions[target].signature;
            for field in signature.inputs.iter().filter(|f| f.kind != Type::Upload) {
                crate::compiler::check::wire::collect(
                    &field.kind,
                    program,
                    field.span,
                    &mut self.decoded,
                )
                .expect("checked wire inputs");
            }
            if let Some(rest) = program
                .http
                .iter()
                .find(|e| e.functions().any(|f| f == target))
                .and_then(|e| e.rest.as_ref())
            {
                let fields = program.definitions[rest.record].columns();
                for field in fields.iter().filter(|f| !f.private) {
                    crate::compiler::check::wire::collect(
                        &field.kind,
                        program,
                        field.span,
                        &mut self.encoded,
                    )
                    .expect("checked REST output");
                }
                continue;
            }
            for field in &signature.outputs {
                crate::compiler::check::wire::collect(
                    &field.kind,
                    program,
                    field.span,
                    &mut self.encoded,
                )
                .expect("checked wire outputs");
            }
        }
    }

    pub fn declarations(&self, program: &Program) -> String {
        if self.decoded.is_empty()
            && self.encoded.is_empty()
            && program.commands.is_empty()
            && !program.has_config()
            && !self.web
        {
            return String::new();
        }
        let mut text = String::from("use dever_runtime::wire::{self, serde};\n");
        for &index in self.decoded.union(&self.encoded) {
            let definition = &program.definitions[index];
            let name = symbol(&definition.name);
            match &definition.shape {
                Shape::Record(fields) => {
                    let columns = definition.columns();
                    if self.decoded.contains(&index) {
                        record(
                            &name,
                            columns,
                            &fields[columns.len()..],
                            program,
                            &mut text,
                            false,
                        );
                    }
                    if self.encoded.contains(&index) {
                        if crate::compiler::check::wire::dynamic(
                            &Type::Named(index),
                            &program.definitions,
                        ) {
                            json::record(&name, columns, program, &mut text);
                        } else {
                            wire::encode(&name, columns, &mut text);
                        }
                    }
                }
                Shape::Choice(variants) => wire::choice(
                    &name,
                    variants,
                    self.decoded.contains(&index),
                    self.encoded.contains(&index),
                    &mut text,
                ),
            }
        }
        settings::emit(program, self.web, &mut text);
        operations::database::declarations(program, self.web, &mut text);
        operations::auth::declarations(program, &mut text);
        job::declarations(program, &mut text);
        text
    }
}

pub(in crate::compiler::emit) fn decode(
    name: &str,
    fields: &[Field],
    program: &Program,
    text: &mut String,
) {
    record(name, fields, &[], program, text, false);
}

pub(super) fn setting(name: &str, fields: &[Field], program: &Program, text: &mut String) {
    record(name, fields, &[], program, text, true);
}

fn record(
    name: &str,
    fields: &[Field],
    relations: &[Field],
    program: &Program,
    text: &mut String,
    setting: bool,
) {
    let decoded = format!("Decode_{}{name}", if setting { "Setting_" } else { "" });
    let range_name = format!("{}{name}", if setting { "setting_" } else { "" });
    text.push_str("#[derive(serde::Deserialize)]\n#[serde(crate = \"dever_runtime::wire::serde\", deny_unknown_fields)]\n");
    text.append_code(format_args!("struct {decoded} {{\n"));
    for (index, field) in fields.iter().enumerate() {
        text.append_code(format_args!("#[serde(rename = {:?})]\n", field.name));
        let has_default = field.model.as_ref().is_some_and(|m| m.default.is_some());
        if has_default {
            text.append_code(format_args!(
                "#[serde(default = \"default_{name}_{index}\")]\n"
            ));
        }
        if field.range.is_some() {
            text.append_code(format_args!(
                "#[serde(deserialize_with = \"range_{range_name}_{index}\")] \n"
            ));
            if !setting && !has_default && matches!(field.kind, Type::Optional(_)) {
                text.push_str("#[serde(default)]\n");
            }
        }
        if setting && field.range.is_none() {
            text.push_str("#[serde(deserialize_with = \"serde::Deserialize::deserialize\")]\n");
        }
        let kind = types::name(&field.kind, Storage::Owned, program);
        let kind = if setting {
            format!("wire::setting::Value<{kind}>")
        } else {
            kind
        };
        text.append_code(format_args!("f{index}: {kind},\n"));
    }
    text.push_str("}\n");
    if setting {
        text.append_code(format_args!("impl wire::setting::Decode for {name} {{ fn decode<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {{\n"));
    } else {
        text.append_code(format_args!("impl<'de> serde::Deserialize<'de> for {name} {{ #[inline(always)] fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {{\n"));
    }
    text.append_code(format_args!(
        "let decoded: {decoded} = wire::object(decoder)?; Ok(Self {{\n"
    ));
    for index in 0..fields.len() {
        text.append_code(format_args!(
            "f{index}: decoded.f{index}{},\n",
            if setting { ".0" } else { "" }
        ));
    }
    // 协议只接收存储字段；客户端不能伪造虚拟关系的加载状态。
    for (offset, field) in relations.iter().enumerate() {
        text.append_code(format_args!(
            "f{}: {}::Unloaded,\n",
            fields.len() + offset,
            types::name(&field.kind, Storage::Owned, program)
        ));
    }
    text.push_str("}) } }\n");
    for (index, field) in fields.iter().enumerate() {
        if let Some(value) = field.model.as_ref().and_then(|m| m.default.as_ref()) {
            text.append_code(format_args!(
                "fn default_{name}_{index}()->{}{{",
                types::name(&field.kind, Storage::Owned, program)
            ));
            default_value(value, program, text);
            text.push_str("}\n");
        }
    }
    for (index, field) in fields.iter().enumerate() {
        let Some(range) = field.range else {
            continue;
        };
        let kind = types::name(&field.kind, Storage::Owned, program);
        let decoded = if setting {
            format!("wire::setting::Value<{kind}>")
        } else {
            kind.clone()
        };
        text.append_code(format_args!("fn range_{range_name}_{index}<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<{decoded}, D::Error> {{ let value: {decoded} = serde::Deserialize::deserialize(decoder)?;\n\n"));
        if setting {
            text.push_str("let value = value.0;\n");
        }
        let optional = matches!(field.kind, Type::Optional(_));
        if optional {
            text.push_str("if let Some(value) = value { ");
        }
        text.push_str("if value < ");
        types::number(range.minimum, text);
        text.push_str(" || value > ");
        types::number(range.maximum, text);
        text.append_code(format_args!(
            " {{ return Err(serde::de::Error::custom({:?})); }}\n",
            format!("{} is outside its declared range", field.name)
        ));
        if optional {
            text.push_str("} ");
        }
        text.push_str(if setting {
            "Ok(wire::setting::Value(value)) }\n"
        } else {
            "Ok(value) }\n"
        });
    }
}

fn default_value(value: &Expression, program: &Program, text: &mut String) {
    match &value.kind {
        ExpressionKind::JsonLiteral { raw, values, depth } => text.append_code(format_args!(
            "dever_runtime::wire::json::Json::compiled_literal({raw:?},{values},{depth})"
        )),
        ExpressionKind::Text(value) => text.append_code(format_args!("{value:?}.to_owned()")),
        ExpressionKind::Number(number) => {
            if let Type::ModelId(source) = value.value_type {
                text.append_code(format_args!("dever_runtime::database::Id::<{source}>("));
                types::number(*number, text);
                text.push(')');
            } else {
                types::number(*number, text);
            }
        }
        ExpressionKind::Bool(value) => text.append_code(format_args!("{value}")),
        ExpressionKind::Null => text.push_str("None"),
        ExpressionKind::Some(value) => {
            text.push_str("Some(");
            default_value(value, program, text);
            text.push(')');
        }
        ExpressionKind::Variant(index, variant, _) => {
            text.push_str(&types::variant(program, *index, *variant))
        }
        _ => unreachable!("checked literal default"),
    }
}

pub(super) fn encode(name: &str, fields: &[Field], text: &mut String) {
    text.append_code(format_args!("impl serde::Serialize for {name} {{ fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{ use serde::ser::SerializeStruct; let mut record = serializer.serialize_struct({name:?}, {})?;\n", fields.len()));
    for (index, field) in fields.iter().enumerate() {
        text.append_code(format_args!(
            "record.serialize_field({:?}, &self.f{index})?;\n",
            field.name
        ));
    }
    text.push_str("record.end() } }\n");
}

pub(super) fn choice(
    name: &str,
    variants: &[Variant],
    decode: bool,
    encode: bool,
    text: &mut String,
) {
    if encode {
        text.append_code(format_args!("impl serde::Serialize for {name} {{ fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {{ serializer.serialize_str(match self {{\n"));
        for variant in variants {
            text.append_code(format_args!(
                "Self::{} => {:?},\n",
                variant.name, variant.name
            ));
        }
        text.push_str("}) } }\n");
    }
    if decode {
        choice_decode(name, variants, text, false);
    }
}

pub(super) fn choice_decode(name: &str, variants: &[Variant], text: &mut String, setting: bool) {
    if setting {
        text.append_code(format_args!("impl wire::setting::Decode for {name} {{ fn decode<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {{\n"));
    } else {
        text.append_code(format_args!("impl<'de> serde::Deserialize<'de> for {name} {{ fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {{\n"));
    }
    text.append_code(format_args!("struct Choice; impl<'de> serde::de::Visitor<'de> for Choice {{ type Value = {name}; fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {{ f.write_str(\"a declared choice name\") }} fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<{name}, E> {{ match value {{\n"));
    for variant in variants {
        text.append_code(format_args!(
            "{:?} => Ok({name}::{}),\n",
            variant.name, variant.name
        ));
    }
    text.push_str(
        "_ => Err(E::custom(\"unknown choice\")) } } } decoder.deserialize_str(Choice) } }\n",
    );
}

pub(crate) fn finite(kind: &Type, value: &str, program: &Program, text: &mut String) {
    match kind {
        Type::Float => text.append_code(format_args!("if !({value}).is_finite() {{ return Err(\"non-finite Float cannot be encoded\".into()); }}\n")),
        Type::List(inner) | Type::Optional(inner) => {
            let mut body = String::new();
            finite(inner, "item", program, &mut body);
            if !body.is_empty() {
                text.append_code(format_args!("for item in ({value}).iter() {{ {body} }}\n"));
            }
        }
        Type::Named(index) => if let Shape::Record(_) = &program.definitions[*index].shape {
            for (index, field) in program.definitions[*index].columns().iter().enumerate() { finite(&field.kind, &format!("({value}).f{index}"), program, text); }
        },
        _ => {}
    }
}

pub(super) fn arguments(signature: &Signature, program: &Program, text: &mut String) {
    let name = symbol(&signature.name);
    text.append_code(format_args!("struct Args_{name} {{\n"));
    for (index, field) in signature.inputs.iter().enumerate() {
        text.append_code(format_args!(
            "f{index}: {},\n",
            types::name(&field.kind, Storage::Owned, program)
        ));
    }
    text.push_str("}\n");
}
