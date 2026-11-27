//! JSON 原语仅做静态适配；错误处理仍由随包库中的普通 rule 承担。

use super::*;

impl Checker<'_> {
    pub(in crate::compiler::check::value) fn decode_json(
        &mut self,
        arguments: &[ast::Expression],
        expected: Option<&Type>,
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        let [argument] = arguments else {
            return Err(Diagnostic::new(
                "C005",
                "dever.json.decode requires one Json argument",
                span,
            ));
        };
        let kind = expected.ok_or_else(|| {
            Diagnostic::new(
                "C005",
                "dever.json.decode requires a concrete output type",
                span,
            )
        })?;
        crate::compiler::check::wire::collect_types(
            kind,
            &self.types.definitions,
            span,
            &mut BTreeSet::new(),
        )?;
        let error = self
            .types
            .named("dever.json.JsonResult", span.source)
            .expect("bundled JSON error");
        let value = self.expression(argument, Some(&Type::Json))?;
        if propagate {
            self.failures.insert(Failure::Choice(error, 1));
        }
        Ok(Self::node(
            ExpressionKind::Builtin(Builtin::Json(JsonOp::Decode(error)), vec![value]),
            kind.clone(),
            span,
        ))
    }

    pub(in crate::compiler::check::value) fn json(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if !self.types.module(span.source).bundled_library() {
            return Err(Diagnostic::new(
                "C003",
                "system primitives belong to the bundled library",
                span,
            ));
        }
        let named = |name| {
            Type::Named(
                self.types
                    .named(name, span.source)
                    .expect("bundled JSON type"),
            )
        };
        let result = || named("JsonResult");
        let (operation, inputs, output) = match name {
            "dever.system.jsonKind" => (JsonOp::Kind, vec![Type::Json], named("Kind")),
            "dever.system.jsonIsEmptyObject" => {
                (JsonOp::IsEmptyObject, vec![Type::Json], Type::Bool)
            }
            "dever.system.jsonDocument" => (
                JsonOp::Document,
                vec![Type::Json],
                named("dever.json.value.ParseResult"),
            ),
            "dever.system.jsonElementValue" => (
                JsonOp::ElementValue,
                vec![Type::Json, Type::Int],
                Type::Optional(Box::new(Type::Json)),
            ),
            "dever.system.jsonFromText" => (JsonOp::FromText, vec![Type::Text], result()),
            "dever.system.jsonToText" => (JsonOp::ToText, vec![Type::Json], Type::Text),
            "dever.system.jsonAsText" => (JsonOp::AsText, vec![Type::Json], named("TextResult")),
            "dever.system.jsonAsInteger" => {
                (JsonOp::AsInteger, vec![Type::Json], named("IntResult"))
            }
            "dever.system.jsonProperty" => (
                JsonOp::Property,
                vec![Type::Json, Type::Text],
                named("PropertyResult"),
            ),
            "dever.system.jsonSetProperty" => (
                JsonOp::SetProperty,
                vec![Type::Json, Type::Text, Type::Json],
                result(),
            ),
            "dever.system.jsonString" => (JsonOp::String, vec![Type::Text], result()),
            "dever.system.jsonInteger" => (JsonOp::Integer, vec![Type::Int], result()),
            "dever.system.jsonBoolean" => (JsonOp::Boolean, vec![Type::Bool], result()),
            "dever.system.jsonNull" => (JsonOp::Null, vec![], Type::Json),
            "dever.system.jsonArray" => (
                JsonOp::Array,
                vec![Type::List(Box::new(Type::Json))],
                result(),
            ),
            "dever.system.jsonObject" => (
                JsonOp::Object,
                vec![Type::Map(Box::new(Type::Text), Box::new(Type::Json))],
                result(),
            ),
            "dever.system.jsonParse" => (
                JsonOp::Parse,
                vec![Type::Text],
                named("dever.json.value.ParseResult"),
            ),
            "dever.system.jsonStringify" => (
                JsonOp::Stringify,
                vec![named("dever.json.value.Document")],
                named("dever.json.value.WriteResult"),
            ),
            "dever.system.jsonDocumentProperty" => (
                JsonOp::DocumentProperty,
                vec![named("dever.json.value.Document"), Type::Int, Type::Text],
                Type::Optional(Box::new(Type::Int)),
            ),
            "dever.system.jsonElement" => (
                JsonOp::Element,
                vec![named("dever.json.value.Document"), Type::Int, Type::Int],
                Type::Optional(Box::new(Type::Int)),
            ),
            _ => return Err(Diagnostic::new("C004", "unknown JSON primitive", span)),
        };
        self.primitive(Builtin::Json(operation), arguments, inputs, output, span)
    }
}
