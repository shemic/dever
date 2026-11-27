//! 字节原语只供随包库适配；应用沿用具名库函数及普通错误合同。

use super::*;

impl Checker<'_> {
    pub(in crate::compiler::check::value) fn bytes(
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
        let (operation, inputs, output) = match name {
            "dever.system.bytesFromText" => (Builtin::BytesFromText, vec![Type::Text], Type::Bytes),
            "dever.system.bytesToText" => (
                Builtin::BytesToText,
                vec![Type::Bytes],
                Type::Named(self.types.named("DecodeResult", span.source).unwrap()),
            ),
            "dever.system.bytesFromBase64" => (
                Builtin::BytesFromBase64,
                vec![Type::Text],
                Type::Named(self.types.named("BufferResult", span.source).unwrap()),
            ),
            "dever.system.bytesFromInts" => (
                Builtin::BytesFromInts,
                vec![Type::List(Box::new(Type::Int))],
                Type::Named(self.types.named("BufferResult", span.source).unwrap()),
            ),
            "dever.system.bytesLength" => (Builtin::Length, vec![Type::Bytes], Type::Int),
            "dever.system.bytesAt" => (
                Builtin::BytesAt,
                vec![Type::Bytes, Type::Int],
                Type::Optional(Box::new(Type::Int)),
            ),
            "dever.system.bytesSlice" => (
                Builtin::BytesSlice,
                vec![Type::Bytes, Type::Int, Type::Int],
                Type::Named(self.types.named("BufferResult", span.source).unwrap()),
            ),
            "dever.system.bytesConcat" => (
                Builtin::BytesConcat,
                vec![Type::Bytes, Type::Bytes],
                Type::Bytes,
            ),
            _ => return Err(Diagnostic::new("C004", "unknown bytes primitive", span)),
        };
        let length = operation == Builtin::Length;
        let mut value = self.primitive(operation, arguments, inputs, output, span)?;
        if length {
            value.range = Some(numeric::Range {
                minimum: numeric::Number::Int(0),
                maximum: numeric::Number::Int(i64::MAX),
            });
        }
        Ok(value)
    }
}
