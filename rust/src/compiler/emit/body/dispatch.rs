//! 配置枚举一次匹配后传递具体私有配置，内部函数不重新查找或校验。
use super::*;
use crate::compiler::emit::AppendCode;
impl Writer<'_> {
    pub(super) fn dispatch(&mut self, dispatch: &Dispatch) {
        let function = &self.program.functions[self.index];
        let group = symbol(&dispatch.group);
        self.output
            .text
            .append_code(format_args!("match &settings.a_{group} {{"));
        for (index, variant) in dispatch.variants.iter().enumerate() {
            self.output
                .text
                .append_code(format_args!("Adapter_{group}::V{index}"));
            if variant.setting.is_some() {
                self.put("(adapter_setting)");
            }
            self.put(" => {");
            let ExpressionKind::Call(target, arguments) = &variant.call.kind else {
                unreachable!()
            };
            if function.signature.outputs.len() > 1 {
                self.put("let result = ");
                self.call(*target, arguments, true);
                self.put(";");
            }
            if !function.failures.is_empty() {
                self.put("Ok(");
            }
            if function.signature.outputs.len() > 1 {
                self.output
                    .text
                    .append_code(format_args!("Out_{} {{", symbol(&function.signature.name)));
                for index in 0..function.signature.outputs.len() {
                    self.output
                        .text
                        .append_code(format_args!("f{index}:result.f{index},"));
                }
                self.put("}");
            } else {
                self.call(*target, arguments, true);
            }
            if !function.failures.is_empty() {
                self.put(")");
            }
            self.put("},");
        }
        self.put("}");
    }
}
