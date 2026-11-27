//! TCP 调用直接使用共享资源；返回 choice 只在这一边界转换，不复制字节。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(in crate::compiler::emit::operations) fn network(
        &mut self,
        operation: StandardOp,
        values: &[Expression],
        output: &Type,
    ) {
        use StandardOp::*;
        let connections = operation == TcpConnections;
        if !connections {
            self.put("match ");
        }
        let direct = match operation {
            TcpConnect => Some("connect"),
            TcpConnectTimeout => Some("connect_timeout"),
            TcpListen => Some("listen"),
            _ => None,
        };
        let arguments = if let Some(function) = direct {
            self.output
                .text
                .append_code(format_args!("dever_runtime::net::{function}("));
            values
        } else {
            self.put("(");
            self.expression(&values[0], false);
            let method = match operation {
                TcpAccept => "accept",
                TcpPort => "port",
                TcpRead => "read",
                TcpWrite => "write",
                TcpTimeout => "timeout",
                TcpClose | TcpCloseListener => "close",
                TcpChunks => "chunks",
                TcpConnections => "connections",
                _ => unreachable!(),
            };
            self.output.text.append_code(format_args!(").{method}("));
            &values[1..]
        };
        for value in arguments {
            self.expression(value, false);
            self.put(",");
        }
        if matches!(operation, TcpConnect | TcpListen) {
            self.put("task_scope");
        }
        if matches!(operation, TcpChunks | TcpConnections) {
            let item = if let Type::AsyncStream(item) = output {
                item.as_ref()
            } else {
                let Type::Named(index) = output else {
                    unreachable!()
                };
                let Shape::Choice(variants) = &self.program.definitions[*index].shape else {
                    unreachable!()
                };
                let Type::AsyncStream(item) = &variants[0].fields[0].kind else {
                    unreachable!()
                };
                item.as_ref()
            };
            let Type::Named(index) = item else {
                unreachable!()
            };
            let success = types::variant(self.program, *index, 0);
            let failed = types::variant(self.program, *index, 1);
            self.output.text.append_code(format_args!("|result| match result {{ Ok(value) => {success}(value), Err(error) => {failed}(error.to_string()) }}"));
        }
        self.put(")");
        if operation.network_suspends() {
            self.put(".await");
        }
        if connections {
            return;
        }
        let Type::Named(index) = output else {
            unreachable!()
        };
        let success = types::variant(self.program, *index, 0);
        let failed = types::variant(
            self.program,
            *index,
            if operation == TcpRead { 2 } else { 1 },
        );
        let ready = match operation {
            TcpRead => format!(
                "Ok(Some(bytes)) => {success}(bytes), Ok(None) => {},",
                types::variant(self.program, *index, 1)
            ),
            TcpWrite | TcpTimeout | TcpClose | TcpCloseListener => format!("Ok(()) => {success},"),
            _ => format!("Ok(value) => {success}(value),"),
        };
        self.output.text.append_code(format_args!(
            " {{ {ready} Err(error) => {failed}(error.to_string()) }}"
        ));
    }
}
