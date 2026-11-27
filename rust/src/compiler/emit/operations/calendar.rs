//! 日历直接调用成熟运行库；只有真实可能失败的操作构造名义结果。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn calendar(&mut self, operation: CalendarOp, values: &[Expression], output: &Type) {
        use CalendarOp::*;
        let method = match operation {
            ParseDatetime => "DateTime::parse",
            FormatDatetime => "DateTime::format",
            ParseDate => "Date::parse",
            FormatDate => "Date::format",
            ParseTime => "Time::parse",
            FormatTime => "Time::format",
            Duration => "Duration::from_millis",
            Add => "DateTime::checked_add",
            Subtract => "DateTime::checked_sub",
            Difference => "DateTime::difference",
        };
        if matches!(output, Type::Named(_)) {
            self.put("match ");
        }
        self.output
            .text
            .append_code(format_args!("dever_runtime::value::calendar::{method}("));
        for value in values {
            self.expression(value, false);
            self.put(",");
        }
        self.put(")");
        if let Type::Named(index) = output {
            self.output.text.append_code(format_args!(
                " {{ Ok(value) => {}(value), Err(message) => {}(message.to_owned()) }}",
                types::variant(self.program, *index, 0),
                types::variant(self.program, *index, 1)
            ));
        }
    }
}
