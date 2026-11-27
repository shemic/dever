//! 表格边界和表达式遍历共用已检查节点，不重新解析源码。
use super::*;

impl FlowStep {
    pub fn end(steps: &[Self], start: usize) -> usize {
        match &steps[start].parallel {
            Some(group) => {
                start
                    + steps[start..]
                        .iter()
                        .take_while(|step| step.parallel.as_ref() == Some(group))
                        .count()
            }
            None => start + 1,
        }
    }
}

impl Statement {
    pub fn value(&self) -> &Expression {
        match self {
            Self::Assign { value, .. } | Self::Action(value) | Self::NonNull { value, .. } => value,
            Self::Check { condition, .. } => condition,
        }
    }
}

impl Expression {
    pub fn local(&self) -> usize {
        let ExpressionKind::Variable(local) = self.kind else {
            unreachable!("checked rule selector")
        };
        local
    }
    pub fn operation(&self) -> &Self {
        match &self.kind {
            ExpressionKind::Capture(capture) => capture.call.operation(),
            ExpressionKind::Some(value) | ExpressionKind::DecimalFromInt(value) => {
                value.operation()
            }
            _ => self,
        }
    }

    /// 返回 false 可以停止当前子树；所有权投影不把一个字段扩大成整条记录。
    pub fn visit(&self, visitor: &mut impl FnMut(&Expression) -> bool) {
        if !visitor(self) {
            return;
        }
        use ExpressionKind::*;
        match &self.kind {
            Rule { selectors, rows } => selectors
                .iter()
                .chain(rows.iter().flat_map(|r| &r.results))
                .for_each(|e| e.visit(visitor)),
            Loop(l) => l.expressions().for_each(|e| e.visit(visitor)),
            Capture(capture) => capture.call.visit(visitor),
            Some(value)
            | DecimalFromInt(value)
            | Unary(_, value)
            | Field(value, _)
            | Fail(value) => value.visit(visitor),
            Call(_, values) | Builtin(_, values) | Variant(_, _, values) | List(values) => {
                for value in values {
                    value.visit(visitor);
                }
            }
            Binary(_, left, right) | UpdateField(left, _, right) => {
                left.visit(visitor);
                right.visit(visitor);
            }
            Record(_, fields) => {
                for (_, value) in fields {
                    value.visit(visitor);
                }
            }
            Map { entries, .. } => {
                for (key, value) in entries {
                    key.visit(visitor);
                    value.visit(visitor);
                }
            }
            Number(_)
            | Text(_)
            | QuerySql { .. }
            | JsonLiteral { .. }
            | Bool(_)
            | Null
            | ApiError(_)
            | Variable(_)
            | Setting(_) => {}
        }
    }
}

impl Builtin {
    pub fn owns(&self, index: usize) -> bool {
        if matches!(self, Self::Task(TaskOp::GroupRun(_))) && index == 0 {
            return false;
        }
        matches!(
            self,
            Self::ModelInput { .. }
                | Self::Database { .. }
                | Self::Enqueue { .. }
                | Self::Authorization(AuthOp::SaveRole)
                | Self::Session(_)
                | Self::Task(_)
                | Self::Stream(StreamOp::New)
                | Self::Append
                | Self::Put
                | Self::Entries
                | Self::BytesFromText
                | Self::Standard(
                    StandardOp::IdFromText
                        | StandardOp::IdToText
                        | StandardOp::StageBytes
                        | StandardOp::UploadPut
                        | StandardOp::UploadClose
                )
                | Self::Json(JsonOp::FromText | JsonOp::ToText)
        ) || (*self == Self::Standard(StandardOp::HttpStart) && index == 2)
            || (*self == Self::BytesConcat && index == 0)
            || (*self == Self::Remove && index == 0)
            || (*self == Self::Channel(ChannelOp::Send) && index == 1)
            || (*self == Self::Standard(StandardOp::HttpSend) && index == 2)
            || (matches!(
                self,
                Self::Standard(
                    StandardOp::HttpRequest
                        | StandardOp::HttpOpen
                        | StandardOp::HttpOpenStream
                        | StandardOp::HttpRespond
                        | StandardOp::HttpWrite
                        | StandardOp::SseStart
                        | StandardOp::SseSend
                        | StandardOp::WsSend
                )
            ) && index == 1)
    }
    /// 局部值及其字段读取没有效果；先求更新值，避免读取自身时复制整个容器。
    pub fn receiver_last(&self, values: &[Expression]) -> bool {
        matches!(self, Self::Append | Self::Put)
            && (matches!(values[0].kind, ExpressionKind::Variable(_))
                || matches!(&values[0].kind, ExpressionKind::Field(base, _)
                    if matches!(base.kind, ExpressionKind::Variable(_))))
    }
}

impl TaskOp {
    pub fn output_target(self) -> Option<usize> {
        match self {
            Self::Parallel(target)
            | Self::Blocking(target)
            | Self::Wait(target)
            | Self::Stop(target)
            | Self::Race(target)
            | Self::Timeout { target, .. } => Some(target),
            _ => None,
        }
    }

    pub fn targets(self, arguments: &[Expression]) -> Vec<usize> {
        match self {
            Self::Run(_) | Self::Group => Vec::new(),
            Self::Parallel(target)
            | Self::Blocking(target)
            | Self::Wait(target)
            | Self::Stop(target) => vec![target],
            Self::Timeout { target, fallback } => vec![target, fallback],
            Self::Race(_) => arguments
                .iter()
                .map(|value| {
                    let Type::Task(target) = value.value_type else {
                        unreachable!()
                    };
                    target
                })
                .collect(),
            Self::GroupRun(_) | Self::GroupWait | Self::GroupStop => {
                let Type::Group(targets) = &arguments[0].value_type else {
                    unreachable!()
                };
                targets.clone()
            }
        }
    }
}
