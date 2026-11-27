//! 标准库的字节原语直接调用成熟容器和薄转换；名义错误由库中的 rule 传播。

use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn bytes(&mut self, operation: Builtin, values: &[Expression], output: &Type) {
        if operation == Builtin::BytesFromText {
            self.put("dever_runtime::Bytes::from((");
            self.expression(&values[0], true);
            self.put(").into_bytes())");
            return;
        }
        let method = match operation {
            Builtin::BytesToText => "to_text",
            Builtin::BytesFromBase64 => "from_base64",
            Builtin::BytesFromInts => "from_ints",
            Builtin::BytesAt => "at",
            Builtin::BytesSlice => "slice",
            Builtin::BytesConcat => "concat",
            _ => unreachable!("bytes primitive"),
        };
        let result = matches!(
            operation,
            Builtin::BytesFromBase64
                | Builtin::BytesToText
                | Builtin::BytesFromInts
                | Builtin::BytesSlice
        );
        if result {
            self.put("match ");
        }
        self.output
            .text
            .append_code(format_args!("dever_runtime::value::bytes::{method}("));
        for (index, value) in values.iter().enumerate() {
            self.expression(value, operation.owns(index));
            self.put(",");
        }
        self.put(")");
        if result {
            let Type::Named(index) = output else {
                unreachable!("bytes result choice")
            };
            self.output.text.append_code(format_args!(
                " {{ Ok(value) => {}(value), Err(message) => {}(message.to_owned()) }}",
                types::variant(self.program, *index, 0),
                types::variant(self.program, *index, 1)
            ));
        }
    }
}
