//! 多实现选择只保留已检查候选；运行期生成具体枚举，不使用动态注册表。
use super::*;
pub struct Dispatch {
    pub group: String,
    pub variants: Vec<AdapterVariant>,
}
pub struct AdapterVariant {
    pub name: String,
    pub setting: Option<usize>,
    pub call: Expression,
}
impl Program {
    pub fn adapter_groups(&self) -> std::collections::BTreeMap<&str, &Dispatch> {
        self.functions
            .iter()
            .filter_map(|f| match &f.body {
                Body::Dispatch(dispatch) => Some((dispatch.group.as_str(), dispatch)),
                _ => None,
            })
            .collect()
    }
    /// 只有派生任务或服务回调需要共享所有权，普通配置保持具体值。
    pub fn shared_settings(&self, adapter: Option<usize>) -> bool {
        if adapter.is_none() && (!self.jobs.is_empty() || !self.http.is_empty()) {
            return true;
        }
        self.functions.iter().any(|function| {
            let Body::Statements { statements, .. } = &function.body else {
                return false;
            };
            let mut shared = false;
            for statement in statements {
                statement.value().visit(&mut |value| {
                    if let ExpressionKind::Builtin(
                        Builtin::Standard(StandardOp::HttpServe { target, .. })
                        | Builtin::Task(
                            TaskOp::Run(target)
                            | TaskOp::GroupRun(target)
                            | TaskOp::Parallel(target)
                            | TaskOp::Blocking(target),
                        ),
                        _,
                    ) = value.kind
                    {
                        let target = &self.functions[target];
                        shared |= adapter.map_or(target.uses_settings, |index| {
                            target.adapter_setting == Some(index)
                        });
                    }
                    !shared
                });
                if shared {
                    return true;
                }
            }
            false
        })
    }
    pub fn selected_setting(&self, index: usize) -> bool {
        self.functions.iter().any(|f| matches!(&f.body, Body::Dispatch(group) if group.variants.iter().any(|v| v.setting == Some(index))))
    }
}
