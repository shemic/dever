//! 日历的错误选择由随包 rule 处理；原语只绑定具体输入与返回类型。
use super::*;

impl Checker<'_> {
    pub(in crate::compiler::check::value) fn calendar(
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
                    .expect("bundled calendar result"),
            )
        };
        use CalendarOp::*;
        let (operation, inputs, output) = match name {
            "dever.system.timeParseDatetime" => {
                (ParseDatetime, vec![Type::Text], named("DateTimeResult"))
            }
            "dever.system.timeFormatDatetime" => {
                (FormatDatetime, vec![Type::DateTime], named("TextResult"))
            }
            "dever.system.timeParseDate" => (ParseDate, vec![Type::Text], named("DateResult")),
            "dever.system.timeFormatDate" => (FormatDate, vec![Type::Date], Type::Text),
            "dever.system.timeParseTime" => (ParseTime, vec![Type::Text], named("TimeResult")),
            "dever.system.timeFormatTime" => (FormatTime, vec![Type::Time], Type::Text),
            "dever.system.timeDuration" => (Duration, vec![Type::Int], Type::Duration),
            "dever.system.timeAdd" => (
                Add,
                vec![Type::DateTime, Type::Duration],
                named("DateTimeResult"),
            ),
            "dever.system.timeSubtract" => (
                Subtract,
                vec![Type::DateTime, Type::Duration],
                named("DateTimeResult"),
            ),
            "dever.system.timeDifference" => (
                Difference,
                vec![Type::DateTime, Type::DateTime],
                named("DurationResult"),
            ),
            _ => return Err(Diagnostic::new("C004", "unknown calendar primitive", span)),
        };
        self.primitive(
            Builtin::Calendar(operation),
            arguments,
            inputs,
            output,
            span,
        )
    }
}
