//! 直接调用文件操作，将系统错误一次转换为随包 choice；成功字节移动交付。
use super::*;
use crate::compiler::emit::AppendCode;
mod http;
mod net;
mod websocket;

impl Writer<'_> {
    pub(super) fn file(&mut self, operation: StandardOp, values: &[Expression], output: &Type) {
        use StandardOp::*;
        self.put("match ");
        if operation == ProcessArguments {
            self.put("dever_runtime::io::arguments(");
        } else if operation == StdoutPrintln {
            self.put("dever_runtime::io::stdout_line(");
            self.expression(&values[0], false);
        } else if matches!(operation, FileOpen | FileCreate) {
            self.put(if operation == FileOpen {
                "dever_runtime::io::File::open("
            } else {
                "dever_runtime::io::File::create("
            });
            self.expression(&values[0], false);
        } else {
            self.put("(");
            self.expression(&values[0], false);
            self.put(match operation {
                FileRead => ").read(",
                FileWrite => ").write(",
                FileClose => ").close(",
                FileChunks => ").chunks(",
                _ => unreachable!("file method"),
            });
            for value in &values[1..] {
                self.expression(value, false);
                self.put(",");
            }
            if operation == FileChunks {
                let Type::Named(result) = output else {
                    unreachable!("stream result")
                };
                let Shape::Choice(variants) = &self.program.definitions[*result].shape else {
                    unreachable!()
                };
                let Type::Stream(item) = &variants[0].fields[0].kind else {
                    unreachable!("stream success payload")
                };
                let Type::Named(event) = item.as_ref() else {
                    unreachable!("read event")
                };
                let ready = types::variant(self.program, *event, 0);
                let failed = types::variant(self.program, *event, 1);
                self.output.text.append_code(format_args!("|result| match result {{ Ok(bytes) => {ready}(bytes), Err(error) => {failed}(error.to_string()) }}"));
            }
        }
        let Type::Named(index) = output else {
            unreachable!("file result choice")
        };
        let variant = |n| types::variant(self.program, *index, n);
        let success = variant(0);
        let error = variant(if operation == FileRead { 2 } else { 1 });
        let result = match operation {
            FileRead => format!(
                "Ok(Some(bytes)) => {success}(bytes), Ok(None) => {},",
                variant(1)
            ),
            FileWrite | FileClose | StdoutPrintln => format!("Ok(()) => {success},"),
            _ => format!("Ok(file) => {success}(file),"),
        };
        self.output.text.append_code(format_args!(
            ") {{ {result} Err(error) => {error}(error.to_string()) }}"
        ));
    }
}
