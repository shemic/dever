//! 测试产物才记录命中行；实参和规则结果保持一次求值。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(in crate::compiler::emit) fn test_operation(
        &mut self,
        operation: TestOp,
        values: &[Expression],
        span: Span,
    ) {
        if operation == TestOp::DrainJobs(false) {
            self.put("{let limit=");
            self.expression(&values[0], false);
            self.put(";if !(1..=10000).contains(&limit){");
            self.fault(span, "Job drain limit must be 1..10000");
            self.put(";}0i64}");
        } else if operation == TestOp::DrainJobs(true) {
            self.put("test_drain(task_scope,database,db_context,settings,");
            self.expression(&values[0], false);
            self.put(").await.unwrap_or_else(|cause| { eprintln!(\"{cause}\"); ");
            self.fault(span, "test Job drain failed");
            self.put("})");
        } else if operation == TestOp::AdvanceClock {
            self.put("dever_runtime::value::calendar::testing::advance(");
            self.expression(&values[0], false);
            self.put(").unwrap_or_else(|cause| { eprintln!(\"{cause}\"); ");
            self.fault(span, "invalid test clock advance");
            self.put("})");
        } else if let TestOp::AssertRow(row) = operation {
            let ExpressionKind::Call(target, args) = &values[0].kind else {
                unreachable!()
            };
            self.put("{let mut selected=None;let _=");
            self.invocation_trace(*target, args, "&mut selected");
            if self.program.functions[*target].effects.suspends {
                self.put(".await");
            }
            if !self.program.functions[*target].failures.is_empty() {
                self.put("?");
            }
            self.output
                .text
                .append_code(format_args!(";if selected!=Some({row}) {{"));
            self.fault(span, "assertRow failed");
            self.put(";} }");
        } else if operation == TestOp::Secret {
            self.put("dever_runtime::value::secret::Secret::from_input((");
            self.expression(&values[0], false);
            self.put(").as_bytes().to_vec())");
        } else {
            self.put("{if !(");
            self.expression(&values[0], false);
            self.put(") {");
            self.fault(
                span,
                if operation == TestOp::AssertEq {
                    "assertEq failed"
                } else {
                    "assert failed"
                },
            );
            self.put(";} }");
        }
    }
}
