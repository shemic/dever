//! 随包库原语共用输入合同检查；业务代码调用有源码的标准函数。
mod bytes;
mod calendar;
mod clock;
mod io;
mod json;
mod resource;
mod standard;

use super::*;

impl Checker<'_> {
    fn primitive(
        &mut self,
        operation: Builtin,
        arguments: &[ast::Expression],
        inputs: Vec<Type>,
        output: Type,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if arguments.len() != inputs.len() {
            return Err(Diagnostic::new(
                "C005",
                "builtin argument count differs",
                span,
            ));
        }
        let values = arguments
            .iter()
            .zip(inputs)
            .map(|(value, kind)| self.expression(value, Some(&kind)))
            .collect::<Result<_, _>>()?;
        Ok(Self::node(
            ExpressionKind::Builtin(operation, values),
            output,
            span,
        ))
    }
}
