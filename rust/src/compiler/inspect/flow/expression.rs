//! 实参先于调用、短路只计算一侧；result 只捕获目标调用，实参失败仍然传播。

use super::*;

impl Builder<'_> {
    pub(super) fn expression(
        &mut self,
        value: &Expression,
        mut from: usize,
        captured: bool,
    ) -> Option<usize> {
        if self.prepared.contains(&std::ptr::from_ref(value)) {
            return Some(from);
        }
        use ExpressionKind::{
            ApiError, Binary, Bool, Builtin, Call, Capture, DecimalFromInt, Fail, Field,
            JsonLiteral, List, Map, Null, Number, QuerySql, Record, Setting, Some as Present, Text,
            Unary, UpdateField, Variable, Variant,
        };
        match &value.kind {
            ExpressionKind::Rule { selectors, rows } => {
                let end = self.node("join", "规则结果", Some(value.span));
                let locals = &self.program.functions[self.flow.symbol]
                    .as_ref()
                    .unwrap()
                    .locals;
                self.rules(
                    rows,
                    selectors.iter().map(|v| locals[v.local()].name.as_str()),
                    &[],
                    value.span,
                    from,
                    Some(end),
                );
                return Some(end);
            }
            ExpressionKind::Loop(l) => {
                let end = self.node("join", "循环结果", Some(value.span));
                let prior = self.failure;
                self.iteration(
                    self.program.functions[self.flow.symbol].as_ref().unwrap(),
                    l,
                    from,
                    Some(end),
                );
                self.failure = prior;
                return Some(end);
            }
            Call(target, arguments) => {
                for argument in arguments {
                    from = self.expression(argument, from, false)?;
                }
                let function = self.program.functions[*target]
                    .as_ref()
                    .expect("checked call");
                let text = self.text(value.span);
                let label = if function.effects.suspends {
                    format!("挂起 · {text}")
                } else if !function.effects.pure() {
                    format!("效果 · {text}")
                } else {
                    text
                };
                let node = self.node("call", label, Some(value.span));
                self.flow.nodes[node].target = Some(function.signature.label.clone());
                self.edge(from, node, "");
                if !captured && !function.failures.is_empty() {
                    self.propagate(node);
                }
                return (captured || function.failure_summary.output.is_some()).then_some(node);
            }
            Capture(capture) => {
                from = self.expression(&capture.call, from, true)?;
                if matches!(&capture.call.kind, Call(target, _) if self.program.functions[*target].as_ref().unwrap().effects.tasks)
                {
                    from = self.step(from, "等待被捕获调用的任务全部释放", value.span);
                }
                from = self.step(from, "将成功或业务错误交给显式 choice", value.span);
            }
            Binary(operation @ (super::Binary::And | super::Binary::Or), left, right) => {
                from = self.expression(left, from, false)?;
                let branch = self.node("branch", self.text(left.span), Some(left.span));
                self.edge(from, branch, "");
                let right_start = self.node("step", "计算右侧", Some(right.span));
                let join = self.node("step", "布尔结果", Some(value.span));
                let and = *operation == super::Binary::And;
                self.edge(branch, right_start, if and { "成立" } else { "不成立" });
                self.edge(
                    branch,
                    join,
                    if and {
                        "不成立，短路"
                    } else {
                        "成立，短路"
                    },
                );
                if let Some(end) = self.expression(right, right_start, false) {
                    self.edge(end, join, "");
                }
                return Some(join);
            }
            Binary(_, left, right) => {
                from = self.expression(left, from, false)?;
                from = self.expression(right, from, false)?;
            }
            Field(inner, _) | Present(inner) | Unary(_, inner) | DecimalFromInt(inner) => {
                from = self.expression(inner, from, false)?;
            }
            Fail(error) => {
                from = self.expression(error, from, false)?;
                let node = self.step(from, self.text(value.span), value.span);
                self.propagate(node);
                return None;
            }
            UpdateField(base, _, updated) => {
                from = self.expression(updated, from, false)?;
                from = self.expression(base, from, false)?;
            }
            Record(_, fields) => {
                for (_, field) in fields {
                    from = self.expression(field, from, false)?;
                }
            }
            Builtin(operation, fields) => {
                for field in fields {
                    from = self.expression(field, from, false)?;
                }
                return self.builtin(value, operation, fields, from, captured);
            }
            Variant(_, _, fields) | List(fields) => {
                for field in fields {
                    from = self.expression(field, from, false)?;
                }
            }
            Map { entries, .. } => {
                for (key, item) in entries {
                    from = self.expression(key, from, false)?;
                    from = self.expression(item, from, false)?;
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
        Some(from)
    }

    fn builtin(
        &mut self,
        value: &Expression,
        operation: &Builtin,
        fields: &[Expression],
        mut from: usize,
        captured: bool,
    ) -> Option<usize> {
        match operation {
            super::Builtin::Standard(StandardOp::HttpServe { target, tls, .. }) => {
                return Some(self.http_serve(value, *target, *tls, from));
            }
            super::Builtin::Task(operation) => {
                return self.task(value, operation, fields, from, captured);
            }
            super::Builtin::Stream(operation) => {
                let mode = match operation {
                    StreamOp::New => "建立共享单次流，尚未拉取",
                    StreamOp::Ticks => "建立惰性计时流，首次拉取时注册定时器",
                    StreamOp::Close if matches!(fields[0].value_type, Type::Stream(_)) => {
                        "关闭流及全部别名，释放源；不关闭外部文件"
                    }
                    StreamOp::Close => "关闭流及全部别名，释放源；不关闭外部通道",
                };
                from = self.step(
                    from,
                    format!("{mode} · {}", self.text(value.span)),
                    value.span,
                );
                if *operation == StreamOp::Ticks {
                    let fault = self.node("end", "计时间隔非法：运行故障", Some(value.span));
                    self.edge(from, fault, "间隔非法");
                }
            }
            super::Builtin::Channel(operation) => {
                let mode = match operation {
                    ChannelOp::New => "创建共享有界通道",
                    ChannelOp::Send => "等待空位，移交消息；取消撤回等待",
                    ChannelOp::Receive => "等待消息；关闭后排空缓冲，再返回 null",
                    ChannelOp::Close => "关闭通道并唤醒等待者，保留缓冲消息",
                };
                let node = self.step(
                    from,
                    format!("{mode} · {}", self.text(value.span)),
                    value.span,
                );
                if matches!(operation, ChannelOp::New | ChannelOp::Send) {
                    let fault = self.node("end", "通道运行故障：收尾后退出", Some(value.span));
                    self.edge(node, fault, "容量非法或通道已关闭");
                }
                return Some(node);
            }
            super::Builtin::Json(JsonOp::Decode(_)) => {
                let node = self.step(from, self.text(value.span), value.span);
                if !captured {
                    self.propagate(node);
                }
                return Some(node);
            }
            super::Builtin::Worker { .. } => {
                let node = self.step(
                    from,
                    "调用外部 Worker：握手后复用会话；响应按 Port 解码",
                    value.span,
                );
                let finish = self.step(
                    node,
                    "交付结果；取消时排空响应，协议故障回收进程组",
                    value.span,
                );
                if !captured {
                    self.propagate(node);
                }
                return Some(finish);
            }
            super::Builtin::Command { .. } => {
                let node = self.step(
                    from,
                    "执行外部命令；并发传递 stdin、读取 stdout/stderr",
                    value.span,
                );
                let finish = self.step(node, "等待退出并回收进程组，交付退出码及输出", value.span);
                if !captured {
                    self.propagate(node);
                }
                return Some(finish);
            }
            super::Builtin::Clock(operation) => {
                let mode = if *operation == ClockOp::Sleep {
                    "挂起"
                } else {
                    "时钟"
                };
                from = self.step(
                    from,
                    format!("{mode} · {}", self.text(value.span)),
                    value.span,
                );
            }
            super::Builtin::Enqueue { job, .. } => {
                let node = self.node(
                    "data",
                    format!("事务入队 · {}", self.text(value.span)),
                    Some(value.span),
                );
                self.flow.nodes[node].target = Some(self.program.jobs[*job].name.clone());
                self.edge(from, node, "");
                if !captured {
                    self.propagate(node);
                }
                return Some(node);
            }
            super::Builtin::Request(operation) => {
                let mode = if operation.writes() {
                    "暂存响应头；成功提交后发送"
                } else {
                    "读取真实 HTTP 请求元数据"
                };
                let node = self.step(
                    from,
                    format!("{mode} · {}", self.text(value.span)),
                    value.span,
                );
                if !captured && operation.fallible() {
                    self.propagate(node);
                }
                return Some(node);
            }
            super::Builtin::Identity(_) => {
                from = self.step(
                    from,
                    format!("读取可信身份 · {}", self.text(value.span)),
                    value.span,
                );
            }
            super::Builtin::Authorization(operation) => {
                let mode = if operation.writes() {
                    "在入口事务中修改授权"
                } else {
                    "读取实时授权"
                };
                let node = self.step(
                    from,
                    format!("{mode} · {}", self.text(value.span)),
                    value.span,
                );
                if !captured {
                    self.propagate(node);
                }
                return Some(node);
            }
            super::Builtin::Session(operation) => {
                let mode = match operation {
                    SessionOp::Issue => "签发当前站点令牌",
                    SessionOp::IssueCookie => "暂存 Cookie，业务与事务成功后发送",
                    SessionOp::ClearCookie => "清浏览器 Cookie；不自动撤销业务会话",
                };
                let node = self.step(
                    from,
                    format!("{mode} · {}", self.text(value.span)),
                    value.span,
                );
                if !captured {
                    self.propagate(node);
                }
                return Some(node);
            }
            super::Builtin::Database {
                record,
                operation,
                relations,
                ..
            } => return Some(self.database(value, *record, operation, relations, from, captured)),
            _ => {}
        }
        Some(from)
    }
}
