//! 通道移交消息，流移动或共享来源；挂起由成熟库负责，不另派生任务。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn stream(&mut self, op: StreamOp, values: &[Expression], span: Span) {
        match op {
            StreamOp::New => {
                let method = if matches!(values[0].value_type, Type::Channel(_)) {
                    "channel"
                } else {
                    "values"
                };
                self.output.text.append_code(format_args!(
                    "<{}>::{method}(",
                    types::name(
                        &Type::AsyncStream(Box::new(match &values[0].value_type {
                            Type::List(inner) | Type::Channel(inner) => *inner.clone(),
                            Type::Bytes => Type::Int,
                            _ => unreachable!("checked stream source"),
                        })),
                        Storage::Owned,
                        self.program
                    )
                ));
                self.expression(&values[0], true);
                if values[0].value_type == Type::Bytes {
                    self.put(".into_iter().map(i64::from)");
                }
                self.put(")");
            }
            StreamOp::Ticks => {
                self.put("dever_runtime::stream::AsyncStream::ticks(");
                self.expression(&values[0], false);
                self.put(").unwrap_or_else(|_| ");
                self.fault(span, "tick period must be positive and representable");
                self.put(")");
            }
            StreamOp::Close => {
                self.put("(");
                self.expression(&values[0], false);
                self.put(").close()");
            }
        }
    }

    pub(super) fn channel(
        &mut self,
        op: ChannelOp,
        values: &[Expression],
        kind: &Type,
        span: Span,
    ) {
        if op == ChannelOp::New {
            self.output.text.append_code(format_args!(
                "<{}>::new(",
                types::name(kind, Storage::Owned, self.program)
            ));
            self.expression(&values[0], false);
            self.put(").unwrap_or_else(|_| ");
            self.fault(span, "channel capacity must be within 1..65536");
            self.put(")");
            return;
        }
        let channel = self.temp();
        self.output
            .text
            .append_code(format_args!("{{ let {channel} = "));
        self.expression(&values[0], false);
        self.put("; ");
        match op {
            ChannelOp::Send => {
                let message = self.temp();
                self.output
                    .text
                    .append_code(format_args!("let {message} = "));
                self.expression(&values[1], true);
                self.output.text.append_code(format_args!(
                    "; {channel}.send({message}).await.unwrap_or_else(|_| "
                ));
                self.fault(span, "channel is closed");
                self.put(")");
            }
            ChannelOp::Receive => {
                self.output
                    .text
                    .append_code(format_args!("{channel}.receive().await.ok()"));
                if matches!(&values[0].value_type, Type::Channel(inner) if matches!(inner.as_ref(), Type::Optional(_)))
                {
                    self.put(".flatten()");
                }
            }
            ChannelOp::Close => self
                .output
                .text
                .append_code(format_args!("{channel}.close()")),
            ChannelOp::New => unreachable!(),
        }
        self.put(" }");
    }
}
