//! 测试原语只在用例源码中可用；参数使用同一类型、比较与失败义务检查。
use super::*;
use crate::compiler::project::Role;
impl Checker<'_> {
    pub(super) fn test_operation(
        &mut self,
        name: &str,
        args: &[ast::Expression],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        if name == "assertRow" {
            return self.assert_row(args, span).map(Some);
        }
        let operation = match name {
            "dever.test.advanceClock" => TestOp::AdvanceClock,
            "dever.test.drainJobs" => TestOp::DrainJobs(!self.types.jobs.is_empty()),
            "assert" => TestOp::Assert,
            "assertEq" => TestOp::AssertEq,
            "secret" => TestOp::Secret,
            _ => return Ok(None),
        };
        if self.types.module(span.source).role != Role::Test {
            return Err(Diagnostic::new(
                "C014",
                "test operations are not allowed in production source",
                span,
            ));
        }
        self.test_settings |= operation == TestOp::DrainJobs(true);
        let count = if operation == TestOp::AssertEq { 2 } else { 1 };
        if args.len() != count {
            return Err(Diagnostic::new(
                "C005",
                "test operation argument count differs",
                span,
            ));
        }
        let values = match operation {
            TestOp::AdvanceClock | TestOp::DrainJobs(_) => {
                vec![self.expression(&args[0], Some(&Type::Int))?]
            }
            TestOp::AssertRow(_) => unreachable!("checked separately"),
            TestOp::Assert => vec![self.expression(&args[0], Some(&Type::Bool))?],
            TestOp::AssertEq => {
                vec![self.binary("==", &args[0], &args[1], Some(&Type::Bool), span)?]
            }
            TestOp::Secret => vec![self.expression(&args[0], Some(&Type::Text))?],
        };
        let kind = if operation == TestOp::Secret {
            Type::Secret
        } else if matches!(operation, TestOp::DrainJobs(_)) {
            Type::Int
        } else {
            Type::Unit
        };
        Ok(Some(Self::node(
            ExpressionKind::Builtin(Builtin::Test(operation), values),
            kind,
            span,
        )))
    }
    fn assert_row(
        &mut self,
        args: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if self.types.module(span.source).role != Role::Test {
            return Err(Diagnostic::new(
                "C014",
                "test operations are not allowed in production source",
                span,
            ));
        }
        let [call, row] = args else {
            return Err(Diagnostic::new(
                "C005",
                "assertRow requires a rule call and a row name",
                span,
            ));
        };
        let ast::ExpressionKind::Literal(ast::Literal::Text(name)) = &row.kind else {
            return Err(Diagnostic::new(
                "C005",
                "assertRow requires a literal row name",
                row.span,
            ));
        };
        let call = self.expression(call, None)?;
        let ExpressionKind::Call(target, _) = &call.kind else {
            return Err(Diagnostic::new(
                "C005",
                "assertRow requires a direct rule call",
                call.span,
            ));
        };
        let Body::Rule(rows) = &self.functions[*target].as_ref().unwrap().body else {
            return Err(Diagnostic::new(
                "C005",
                "assertRow requires a rule",
                call.span,
            ));
        };
        let index = rows
            .iter()
            .position(|r| r.name.as_ref() == Some(name))
            .ok_or_else(|| Diagnostic::new("C004", "unknown rule row", row.span))?;
        Ok(Self::node(
            ExpressionKind::Builtin(Builtin::Test(TestOp::AssertRow(index)), vec![call]),
            Type::Unit,
            span,
        ))
    }
}
