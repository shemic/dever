//! 时钟读取保持同步，休眠直接 await；没有每步 Task、队列或运行时表。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn clock(&mut self, operation: ClockOp, values: &[Expression], output: &Type) {
        let Type::Named(index) = output else {
            unreachable!("clock result choice")
        };
        self.put("match ");
        match operation {
            ClockOp::Now => self.put("dever_runtime::value::calendar::DateTime::now()"),
            ClockOp::UnixMillis => self.put("dever_runtime::value::calendar::DateTime::now().map(dever_runtime::value::calendar::DateTime::millis)"),
            ClockOp::MonotonicNanos => self.put("dever_runtime::value::calendar::monotonic_nanos()"),
            ClockOp::Sleep => {
                self.put("dever_runtime::task::sleep(");
                self.expression(&values[0], false);
                self.put(").await");
            }
        }
        self.output.text.append_code(format_args!(
            " {{ Ok(value) => {}{}, Err(message) => {}(message.to_owned()) }}",
            types::variant(self.program, *index, 0),
            if operation != ClockOp::Sleep {
                "(value)"
            } else {
                ""
            },
            types::variant(self.program, *index, 1)
        ));
    }
}
