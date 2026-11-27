//! 共享句柄和消息直接传入运行库，边界只转换错误 choice。
use super::*;
use crate::compiler::emit::AppendCode;
impl Writer<'_> {
    pub(in crate::compiler::emit::operations) fn websocket(
        &mut self,
        operation: StandardOp,
        values: &[Expression],
        output: &Type,
    ) {
        use StandardOp::*;
        let messages = operation == WsMessages;
        if !messages {
            self.put("match ");
        }
        let direct = match operation {
            WsConnect => Some("connect"),
            WsOpen => Some("open"),
            WsAccept => Some("accept"),
            _ => None,
        };
        if let Some(function) = direct {
            self.output
                .text
                .append_code(format_args!("dever_runtime::http::websocket::{function}("));
            for value in &values[..values.len() - 1] {
                self.expression(value, false);
                self.put(",");
            }
            self.put("&{ let limits = ");
            self.expression(values.last().unwrap(), false);
            self.put("; dever_runtime::http::websocket::Limits { message_bytes: limits.f0, idle_ms: limits.f1, write_ms: limits.f2 } }");
            if matches!(operation, WsConnect | WsOpen) {
                self.put(", task_scope");
            }
        } else {
            self.put("(");
            self.expression(&values[0], false);
            let method = match operation {
                WsSend => "send",
                WsReceive => "receive",
                WsMessages => "messages",
                WsClose => "close",
                _ => unreachable!(),
            };
            self.output.text.append_code(format_args!(").{method}("));
            for (index, value) in values.iter().enumerate().skip(1) {
                if index > 1 {
                    self.put(",");
                }
                self.expression(value, operation == WsSend);
            }
        }
        let kind = if let Type::AsyncStream(item) = output {
            item.as_ref()
        } else {
            output
        };
        let Type::Named(index) = kind else {
            unreachable!()
        };
        let success = types::variant(self.program, *index, 0);
        let error = types::variant(
            self.program,
            *index,
            if operation == WsReceive { 2 } else { 1 },
        );
        if messages {
            self.output.text.append_code(format_args!("|result| match result {{ Ok(value) => {success}(value), Err(error) => {error}(error.to_string()) }})"));
            return;
        }
        self.put(").await { ");
        match operation {
            WsSend | WsClose => self
                .output
                .text
                .append_code(format_args!("Ok(()) => {success},")),
            WsReceive => self.output.text.append_code(format_args!(
                "Ok(Some(value)) => {success}(value), Ok(None) => {},",
                types::variant(self.program, *index, 1)
            )),
            _ => self
                .output
                .text
                .append_code(format_args!("Ok(value) => {success}(value),")),
        }
        self.output
            .text
            .append_code(format_args!("Err(error) => {error}(error.to_string()) }}"));
    }
}
