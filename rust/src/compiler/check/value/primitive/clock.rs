//! 时钟原语只属于随包库；业务仍调用可导航的 flow，效果不靠函数名字猜测。
use super::*;

impl Checker<'_> {
    pub(in crate::compiler::check::value) fn clock(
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
            "dever.system.timeNow" => (ClockOp::Now, vec![], "DateTimeResult"),
            "dever.system.timeSleep" => (ClockOp::Sleep, vec![Type::Int], "SleepResult"),
            "dever.system.timeUnixMillis" => (ClockOp::UnixMillis, vec![], "ClockResult"),
            "dever.system.timeMonotonicNanos" => (ClockOp::MonotonicNanos, vec![], "ClockResult"),
            _ => unreachable!("resolved clock primitive"),
        };
        let output = Type::Named(
            self.types
                .named(output, span.source)
                .expect("bundled clock result"),
        );
        self.primitive(Builtin::Clock(operation), arguments, inputs, output, span)
    }
}
