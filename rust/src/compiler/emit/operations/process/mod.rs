//! 嵌入可执行镜像，参数借用、字节共享，进程结果仅作一次具体字段转换。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn command(
        &mut self,
        command: &Builtin,
        values: &[Expression],
        output: &Type,
        span: Span,
    ) {
        let Builtin::Command {
            entry,
            timeout_ms,
            output_limit,
            error,
        } = command
        else {
            unreachable!("command operation")
        };
        let error = *error;
        let image = crate::compiler::project::external::symbol(&self.sources[span.source], entry);
        let Type::Named(record) = output else {
            unreachable!("process Output")
        };
        let output = symbol(&self.program.definitions[*record].name);
        let failure = symbol(&self.program.definitions[error].name);
        let variant = types::variant(self.program, error, 0);
        self.output.text.append_code(format_args!("{{ let executable = {image}.prepare(task_scope).await.map_err(|error| Failure::{failure}({variant}(error.to_string())))?; let value = dever_runtime::process::run(task_scope, &executable, "));
        self.expression(&values[0], false);
        self.put(", ");
        self.expression(&values[1], false);
        self.output.text.append_code(format_args!(", dever_runtime::process::Limits {{ timeout_ms:{timeout_ms}, output_limit:{output_limit} }}).await.map_err(|error| Failure::{failure}({variant}(error.to_string())))?; {output} {{ f0:value.code, f1:value.stdout, f2:value.stderr }} }}"));
    }
}
