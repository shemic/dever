//! 直接生成成熟库调用；码点语义和严格解析使用薄适配。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn standard(
        &mut self,
        operation: StandardOp,
        values: &[Expression],
        output: &Type,
        span: Span,
    ) {
        use StandardOp::*;
        if operation == UploadClose {
            self.put("drop(");
            self.expression(&values[0], true);
            self.put(")");
            return;
        }
        if operation == StageBytes {
            let Type::Named(index) = output else {
                unreachable!("storage result")
            };
            let ok = types::variant(self.program, *index, 0);
            let err = types::variant(self.program, *index, 1);
            self.put("match db_context.stage_bytes(&database.files, database.storage.tenant(),");
            self.expression(&values[0], true);
            self.output.text.append_code(format_args!(
                ") {{ Ok(key)=>{ok}(key), Err(error)=>{err}(error.to_string()) }}"
            ));
            return;
        }
        if operation == UploadPut {
            let Type::Named(index) = output else {
                unreachable!("storage result")
            };
            let ok = types::variant(self.program, *index, 0);
            let err = types::variant(self.program, *index, 1);
            self.put("match (");
            self.expression(&values[0], true);
            self.output.text.append_code(format_args!(").put(task_scope).await {{ Ok(key)=>{ok}(key), Err(error)=>{err}(error.to_string()) }}"));
            return;
        }
        if let HttpServe { target, tls, live } = operation {
            self.http_serve(target, tls, live, values, output);
            return;
        }
        if matches!(
            operation,
            HttpSend | HttpRequest | HttpOpen | HttpOpenStream
        ) {
            self.http_send(operation, values, output);
            return;
        }
        if matches!(operation, HttpClient | HttpCloseClient) {
            self.http_client(operation == HttpCloseClient, values, output);
            return;
        }
        if matches!(
            operation,
            HttpRespond | HttpStart | HttpWrite | HttpFinish | SseStart | SseSend
        ) {
            self.http_reply(operation, values, output);
            return;
        }
        if matches!(
            operation,
            WsConnect | WsOpen | WsAccept | WsSend | WsReceive | WsMessages | WsClose
        ) {
            self.websocket(operation, values, output);
            return;
        }
        if operation.network() {
            self.network(operation, values, output);
            return;
        }
        if matches!(
            operation,
            FileOpen
                | FileCreate
                | FileRead
                | FileWrite
                | FileClose
                | FileChunks
                | StdoutPrintln
                | ProcessArguments
        ) {
            self.file(operation, values, output);
            return;
        }
        if matches!(operation, IdFromText | IdToText) {
            self.put(if operation == IdFromText {
                "dever_runtime::value::Id::from("
            } else {
                "("
            });
            self.expression(&values[0], true);
            self.put(if matches!(values[0].value_type, Type::ModelId(_)) {
                ".0.to_string())"
            } else if operation == IdFromText {
                ")"
            } else {
                ").into_text()"
            });
            return;
        }
        let function = match operation {
            TlsSystem => Some("tls::system"),
            TlsClient => Some("tls::client"),
            TlsServer => Some("tls::server"),
            Token => Some("crypto::token"),
            PasswordHash => Some("crypto::password_hash"),
            PasswordVerify => Some("crypto::password_verify"),
            Sha256 => Some("crypto::sha256"),
            HmacSha256 => Some("crypto::hmac_sha256"),
            ConstantTimeEq => Some("crypto::constant_time_eq"),
            UuidParse => Some("value::uuid::Uuid::parse"),
            TextCodepoint => Some("value::text::codepoint"),
            TextFromCodepoint => Some("value::text::from_codepoint"),
            TextAt => Some("value::text::at"),
            TextSlice => Some("value::text::slice"),
            TextIndexOf => Some("value::text::index_of"),
            TextSplit => Some("value::text::split"),
            FloatParse => Some("value::parse::float"),
            DecimalParse => Some("value::parse::decimal"),
            DecimalFromInt => Some("value::decimal::Decimal::from_int"),
            _ => None,
        };
        if let Some(function) = function {
            let result = matches!(
                operation,
                Token | PasswordHash | PasswordVerify | TlsClient | TlsServer
            );
            if result {
                self.put("match ");
            }
            self.output
                .text
                .append_code(format_args!("dever_runtime::{function}("));
            for value in values {
                self.expression(value, false);
                self.put(",");
            }
            self.put(")");
            if result {
                let Type::Named(index) = output else {
                    unreachable!("standard result choice")
                };
                let message = if matches!(operation, TlsClient | TlsServer) {
                    "message.to_string()"
                } else {
                    "message.into()"
                };
                self.output.text.append_code(format_args!(
                    " {{ Ok(value) => {}(value), Err(message) => {}({message}) }}",
                    types::variant(self.program, *index, 0),
                    types::variant(self.program, *index, 1)
                ));
            }
            return;
        }
        self.put("(");
        self.expression(&values[0], false);
        self.put(")");
        let method = match operation {
            TextTrim => "trim().to_owned",
            TextLower => "to_lowercase",
            TextUpper => "to_uppercase",
            TextContains => "contains",
            TextStartsWith => "starts_with",
            TextEndsWith => "ends_with",
            TextReplace => "replace",
            TextIsEmpty => "is_empty",
            TextJoin => "join",
            IntParse => "parse::<i64>",
            IntToText | FloatToText | DecimalToText | UuidToText => "to_string",
            FloatFromInt => {
                self.put(" as f64");
                return;
            }
            DecimalRound => "round",
            FloatSqrt => "sqrt",
            FloatSin => "sin",
            FloatCos => "cos",
            FloatLog => "ln",
            FloatPow => "powf",
            FloatIsNan => "is_nan",
            FloatIsFinite => "is_finite",
            FloatIsInfinite => "is_infinite",
            _ => unreachable!("function primitives handled above"),
        };
        self.output.text.append_code(format_args!(".{method}("));
        for value in &values[1..] {
            self.expression(value, false);
            self.put(",");
        }
        self.put(")");
        if operation == IntParse {
            self.put(".ok()");
        } else if operation == DecimalRound {
            self.put(".unwrap_or_else(|| ");
            self.fault(span, "decimal rounding fault");
            self.put(")");
        }
    }
}
