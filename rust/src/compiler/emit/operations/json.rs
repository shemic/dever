//! 原文直接移动，文档节点直接使用运行库类型；不建立另一棵动态 JSON 树。

use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn json(&mut self, operation: JsonOp, values: &[Expression], output: &Type) {
        if let JsonOp::Decode(error) = operation {
            self.json_decode(values, output, error);
            self.put("?");
            return;
        }
        if operation == JsonOp::Kind {
            let Type::Named(index) = output else {
                unreachable!()
            };
            let definition = &self.program.definitions[*index];
            let Shape::Choice(variants) = &definition.shape else {
                unreachable!()
            };
            self.put("match dever_runtime::wire::json::Json::kind(");
            self.expression(&values[0], false);
            self.put(") {");
            for variant in variants {
                self.output.text.append_code(format_args!(
                    "dever_runtime::wire::json::Kind::{0} => {1}::{0},",
                    variant.name,
                    symbol(&definition.name)
                ));
            }
            self.put("}");
            return;
        }
        let result = !matches!(
            operation,
            JsonOp::ToText
                | JsonOp::IsEmptyObject
                | JsonOp::Null
                | JsonOp::DocumentProperty
                | JsonOp::Element
                | JsonOp::ElementValue
        );
        if result {
            self.put("match ");
        }
        let method = match operation {
            JsonOp::Kind => unreachable!("kind handled above"),
            JsonOp::IsEmptyObject => "is_empty_object",
            JsonOp::Document => "document",
            JsonOp::ElementValue => "element_value",
            JsonOp::Encode => "encode",
            JsonOp::Decode(_) => unreachable!("decode handled above"),
            JsonOp::FromText => "from_text",
            JsonOp::ToText => "into_text",
            JsonOp::AsText => "as_text",
            JsonOp::AsInteger => "as_integer",
            JsonOp::Property => "property",
            JsonOp::SetProperty => "set_property",
            JsonOp::String => "string",
            JsonOp::Integer => "integer",
            JsonOp::Boolean => "boolean",
            JsonOp::Null => "null",
            JsonOp::Array => "array",
            JsonOp::Object => "object",
            JsonOp::Parse => "parse",
            JsonOp::Stringify => "stringify",
            JsonOp::DocumentProperty => "property",
            JsonOp::Element => "element",
        };
        let module = if matches!(
            operation,
            JsonOp::Parse | JsonOp::Stringify | JsonOp::DocumentProperty | JsonOp::Element
        ) {
            "document"
        } else {
            "json::Json"
        };
        if operation == JsonOp::Encode {
            self.json_encode(&values[0]);
        } else if operation == JsonOp::Stringify {
            let document = self.temp();
            // 先绑定一次，避免重复求值文档表达式。
            self.output
                .text
                .append_code(format_args!("{{ let {document} = "));
            self.expression(&values[0], false);
            self.output.text.append_code(format_args!(
                "; dever_runtime::wire::document::stringify({document}.f0, &{document}.f1) }}"
            ));
        } else {
            self.output
                .text
                .append_code(format_args!("dever_runtime::wire::{module}::{method}("));
            for (index, value) in values.iter().enumerate() {
                if index == 0 && matches!(operation, JsonOp::DocumentProperty | JsonOp::Element) {
                    self.put("&(");
                    self.expression(value, false);
                    self.put(").f1");
                } else {
                    self.expression(
                        value,
                        matches!(operation, JsonOp::FromText | JsonOp::ToText),
                    );
                }
                self.put(",");
            }
            self.put(")");
        }
        if !result {
            return;
        }
        let Type::Named(index) = output else {
            unreachable!("JSON result choice")
        };
        let success = types::variant(self.program, *index, 0);
        let failure = types::variant(self.program, *index, 1);
        if matches!(operation, JsonOp::Parse | JsonOp::Document) {
            let Shape::Choice(variants) = &self.program.definitions[*index].shape else {
                unreachable!()
            };
            let document = types::name(&variants[0].fields[0].kind, Storage::Owned, self.program);
            self.output.text.append_code(format_args!(" {{ Ok((root, nodes)) => {success}({document} {{ f0: root, f1: nodes }}), Err(error) => {failure}(error.position, error.message) }}"));
        } else if operation == JsonOp::Stringify {
            self.output.text.append_code(format_args!(" {{ Ok(value) => {success}(value), Err(error) => {failure}(error.node, error.message) }}"));
        } else {
            self.output.text.append_code(format_args!(
                " {{ Ok(value) => {success}(value), Err(message) => {failure}(message) }}"
            ));
        }
    }

    pub(in crate::compiler::emit) fn json_encode(&mut self, value: &Expression) {
        let argument = self.temp();
        self.output
            .text
            .append_code(format_args!("{{ let {argument} = "));
        self.expression(value, false);
        self.put("; ");
        self.json_encode_value(&value.value_type, value.span, &format!("&{argument}"));
        self.put(" }");
    }

    pub(super) fn json_encode_value(&mut self, kind: &Type, span: Span, source: &str) {
        crate::compiler::check::wire::collect(kind, self.program, span, &mut self.codecs.encoded)
            .expect("checked JSON encoding");
        let mut finite = String::new();
        application::wire::finite(kind, source, self.program, &mut finite);
        if !finite.is_empty() {
            self.output.text.append_code(format_args!(
                "(|| -> Result<dever_runtime::wire::json::Json, String> {{ {finite}"
            ));
        }
        if crate::compiler::check::wire::dynamic(kind, &self.program.definitions) {
            self.put("dever_runtime::wire::json::Json::encode_with(|output| ");
            application::json::value(kind, source, self.program, &mut self.output.text);
            self.put(")");
        } else {
            self.output.text.append_code(format_args!(
                "dever_runtime::wire::json::Json::encode({source})"
            ));
        }
        if !finite.is_empty() {
            self.put(" })()");
        }
    }

    pub(in crate::compiler::emit) fn json_decode(
        &mut self,
        values: &[Expression],
        output: &Type,
        error: usize,
    ) {
        crate::compiler::check::wire::collect(
            output,
            self.program,
            values[0].span,
            &mut self.codecs.decoded,
        )
        .expect("checked JSON decoding");
        let kind = types::name(output, Storage::Owned, self.program);
        self.output.text.append_code(format_args!(
            "dever_runtime::wire::json::Json::decode::<{kind}>("
        ));
        self.expression(&values[0], false);
        self.output
            .text
            .append_code(format_args!(", {}", self.program.sensitive(output)));
        self.output.text.append_code(format_args!(
            ").map_err(|message| Failure::{}({}(message)))",
            symbol(&self.program.definitions[error].name),
            types::variant(self.program, error, 1)
        ));
    }
}
