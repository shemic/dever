//! 文本和数值库仅绑定具体类型，执行交给 Rust 标准库与已有 Decimal 实现。
use super::*;

impl Checker<'_> {
    pub(in crate::compiler::check::value) fn standard(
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
        use StandardOp::*;
        use Type::*;
        if name.starts_with("dever.system.ws") {
            return self.websocket(name, arguments, span);
        }
        if matches!(
            name,
            "dever.system.httpServe"
                | "dever.system.httpServeTls"
                | "dever.system.httpServeLive"
                | "dever.system.httpServeLiveTls"
        ) {
            return self.http_serve(
                name.ends_with("Tls"),
                name.contains("Live"),
                arguments,
                span,
            );
        }
        if matches!(
            name,
            "dever.system.fileOpen"
                | "dever.system.fileCreate"
                | "dever.system.fileRead"
                | "dever.system.fileWrite"
                | "dever.system.fileClose"
                | "dever.system.fileChunks"
                | "dever.system.stdoutPrintln"
                | "dever.system.processArguments"
                | "dever.system.tlsClient"
                | "dever.system.tlsServer"
                | "dever.system.httpSend"
                | "dever.system.httpClient"
                | "dever.system.httpRequest"
                | "dever.system.httpOpen"
                | "dever.system.httpOpenStream"
                | "dever.system.httpCloseClient"
                | "dever.system.httpRespond"
                | "dever.system.httpStart"
                | "dever.system.httpWrite"
                | "dever.system.httpFinish"
                | "dever.system.sseStart"
                | "dever.system.sseSend"
        ) || name.starts_with("dever.system.tcp")
        {
            return self.io(name, arguments, span);
        }
        let (operation, inputs, output) = match name {
            "dever.system.uploadPut" | "dever.system.stageBytes" => (
                if name.ends_with("stageBytes") {
                    StageBytes
                } else {
                    UploadPut
                },
                vec![if name.ends_with("stageBytes") {
                    Bytes
                } else {
                    Upload
                }],
                Named(
                    self.types
                        .named("PutResult", span.source)
                        .expect("bundled storage result"),
                ),
            ),
            "dever.system.tlsSystem" => (TlsSystem, vec![], ClientTls),
            "dever.system.cryptoToken"
            | "dever.system.cryptoPasswordHash"
            | "dever.system.cryptoPasswordVerify" => {
                let (operation, inputs, result) = match name {
                    "dever.system.cryptoToken" => (Token, vec![Int], "TokenResult"),
                    "dever.system.cryptoPasswordHash" => (PasswordHash, vec![Secret], "HashResult"),
                    _ => (PasswordVerify, vec![Secret, Text], "VerifyResult"),
                };
                (
                    operation,
                    inputs,
                    Named(
                        self.types
                            .named(result, span.source)
                            .expect("bundled crypto result"),
                    ),
                )
            }
            "dever.system.cryptoSha256" => (Sha256, vec![Bytes], Bytes),
            "dever.system.cryptoHmacSha256" => (HmacSha256, vec![Secret, Bytes], Bytes),
            "dever.system.cryptoConstantTimeEq" => (ConstantTimeEq, vec![Bytes, Bytes], Bool),
            "dever.system.idFromText" => (IdFromText, vec![Text], Id),
            "dever.system.idToText" => (IdToText, vec![Id], Text),
            "dever.system.uuidParse" => (UuidParse, vec![Text], Optional(Box::new(Uuid))),
            "dever.system.uuidToText" => (UuidToText, vec![Uuid], Text),
            "dever.system.textTrim" => (TextTrim, vec![Text], Text),
            "dever.system.textLower" => (TextLower, vec![Text], Text),
            "dever.system.textUpper" => (TextUpper, vec![Text], Text),
            "dever.system.textCodepoint" => (TextCodepoint, vec![Text], Optional(Box::new(Int))),
            "dever.system.textFromCodepoint" => {
                (TextFromCodepoint, vec![Int], Optional(Box::new(Text)))
            }
            "dever.system.textAt" => (TextAt, vec![Text, Int], Optional(Box::new(Text))),
            "dever.system.textSlice" => (TextSlice, vec![Text, Int, Int], Optional(Box::new(Text))),
            "dever.system.textIndexOf" => (TextIndexOf, vec![Text, Text], Optional(Box::new(Int))),
            "dever.system.textContains" => (TextContains, vec![Text, Text], Bool),
            "dever.system.textStartsWith" => (TextStartsWith, vec![Text, Text], Bool),
            "dever.system.textEndsWith" => (TextEndsWith, vec![Text, Text], Bool),
            "dever.system.textSplit" => (TextSplit, vec![Text, Text], List(Box::new(Text))),
            "dever.system.textReplace" => (TextReplace, vec![Text, Text, Text], Text),
            "dever.system.textIsEmpty" => (TextIsEmpty, vec![Text], Bool),
            "dever.system.textJoin" => (TextJoin, vec![List(Box::new(Text)), Text], Text),
            "dever.system.intParse" => (IntParse, vec![Text], Optional(Box::new(Int))),
            "dever.system.intToText" => (IntToText, vec![Int], Text),
            "dever.system.floatFromInt" => (FloatFromInt, vec![Int], Float),
            "dever.system.floatParse" => (FloatParse, vec![Text], Optional(Box::new(Float))),
            "dever.system.floatToText" => (FloatToText, vec![Float], Text),
            "dever.system.decimalRound" => (DecimalRound, vec![Decimal, Int], Decimal),
            "dever.system.decimalParse" => (DecimalParse, vec![Text], Optional(Box::new(Decimal))),
            "dever.system.decimalToText" => (DecimalToText, vec![Decimal], Text),
            "dever.system.decimalFromInt" => (DecimalFromInt, vec![Int], Decimal),
            "dever.system.floatSqrt" => (FloatSqrt, vec![Float], Float),
            "dever.system.floatSin" => (FloatSin, vec![Float], Float),
            "dever.system.floatCos" => (FloatCos, vec![Float], Float),
            "dever.system.floatLog" => (FloatLog, vec![Float], Float),
            "dever.system.floatPow" => (FloatPow, vec![Float, Float], Float),
            "dever.system.floatIsNan" => (FloatIsNan, vec![Float], Bool),
            "dever.system.floatIsFinite" => (FloatIsFinite, vec![Float], Bool),
            "dever.system.floatIsInfinite" => (FloatIsInfinite, vec![Float], Bool),
            _ => return Err(Diagnostic::new("C004", "unknown standard primitive", span)),
        };
        self.primitive(
            Builtin::Standard(operation),
            arguments,
            inputs,
            output,
            span,
        )
    }
}
