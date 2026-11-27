//! 提交保存输入义务；只有实际等待的成功路径才能兑现处理承诺。
use super::*;

impl State<'_> {
    pub(super) fn task(
        &mut self,
        operation: TaskOp,
        arguments: &[Expression],
        captured: bool,
    ) -> Result<ErrorValue, Diagnostic> {
        match operation {
            TaskOp::Parallel(target) | TaskOp::Blocking(target) => {
                let values = arguments
                    .iter()
                    .map(|value| self.expression(value))
                    .collect::<Result<Vec<_>, _>>()?;
                self.call_values(target, &values, captured)
            }
            TaskOp::Run(_) => Ok(ErrorValue {
                task: Some(
                    arguments
                        .iter()
                        .map(|v| self.expression(v))
                        .collect::<Result<_, _>>()?,
                ),
                ..ErrorValue::default()
            }),
            TaskOp::Group => {
                self.expression(&arguments[0])?;
                Ok(ErrorValue::default())
            }
            TaskOp::GroupRun(target) => {
                let ExpressionKind::Variable(local) = arguments[0].kind else {
                    unreachable!()
                };
                let values = arguments[1..]
                    .iter()
                    .map(|v| self.expression(v))
                    .collect::<Result<_, _>>()?;
                self.values[local].group.push((target, values));
                Ok(ErrorValue::default())
            }
            TaskOp::GroupWait => {
                let group = self.expression(&arguments[0])?;
                let before = self.pending.clone();
                let may_cancel = captured
                    && group.group.iter().any(|(target, _)| {
                        let function = self.functions[*target].as_ref().unwrap();
                        !function.failures.is_empty() || function.unknown_failures
                    });
                for (target, values) in group.group {
                    self.call_values(target, &values, captured)?;
                }
                if may_cancel {
                    self.pending.extend(before);
                }
                Ok(ErrorValue::default())
            }
            TaskOp::Wait(target) => {
                let values = self.expression(&arguments[0])?.task.expect("checked run");
                self.call_values(target, &values, captured)
            }
            TaskOp::Stop(_) | TaskOp::GroupStop => {
                self.expression(&arguments[0])?;
                Ok(ErrorValue::default())
            }
            TaskOp::Timeout { target, fallback } => {
                let values = self.expression(&arguments[0])?.task.expect("checked run");
                self.expression(&arguments[1])?;
                self.task_alternatives(&[(target, values), (fallback, Vec::new())], captured)
            }
            TaskOp::Race(_) => {
                let alternatives = arguments
                    .iter()
                    .map(|argument| {
                        let Type::Task(target) = argument.value_type else {
                            unreachable!()
                        };
                        Ok((
                            target,
                            self.expression(argument)?.task.expect("checked run"),
                        ))
                    })
                    .collect::<Result<Vec<_>, Diagnostic>>()?;
                self.task_alternatives(&alternatives, captured)
            }
        }
    }

    fn task_alternatives(
        &mut self,
        alternatives: &[(usize, Vec<ErrorValue>)],
        captured: bool,
    ) -> Result<ErrorValue, Diagnostic> {
        let before = self.pending.clone();
        let terminated = self.terminated;
        let mut remaining = BTreeSet::new();
        let mut output: Option<ErrorValue> = None;
        for (target, inputs) in alternatives {
            self.pending = before.clone();
            self.terminated = terminated;
            let value = self.call_values(*target, inputs, captured)?;
            let function = self.functions[*target].as_ref().unwrap();
            let succeeds = function.failure_summary.output.is_some();
            if succeeds
                || (captured && (!function.failures.is_empty() || function.unknown_failures))
            {
                remaining.extend(&self.pending);
            }
            if succeeds {
                if let Some(output) = &mut output {
                    output.merge(&value);
                } else {
                    output = Some(value);
                }
            }
        }
        // 分支并集留下任一路径未处理的输入；不同结果的错误义务也不能遗漏。
        self.pending = self.expand(&remaining)?;
        self.terminated = terminated || (output.is_none() && !captured);
        Ok(output.unwrap_or_default())
    }
}
