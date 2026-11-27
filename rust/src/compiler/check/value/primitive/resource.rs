//! 通道和流保留具体元素类型；共享身份与单次消费不转成普通值复制。
use super::*;

impl Checker<'_> {
    pub(in crate::compiler::check::value) fn channel_new(
        &mut self,
        element: &ast::TypeRef,
        capacity: &ast::Expression,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if !element.bounds.is_empty() {
            return Err(Diagnostic::new(
                "C005",
                "numeric constraints belong to a field or parameter",
                element.span,
            ));
        }
        let element = self.types.reference(element)?;
        let kind = Type::Channel(Box::new(element));
        self.types.validate(&kind, span)?;
        let capacity = self.expression(capacity, Some(&Type::Int))?;
        Ok(Self::node(
            ExpressionKind::Builtin(Builtin::Channel(ChannelOp::New), vec![capacity]),
            kind,
            span,
        ))
    }

    pub(in crate::compiler::check::value) fn channel_operation(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let count = if name == "send" { 2 } else { 1 };
        if arguments.len() != count {
            return Err(Diagnostic::new(
                "C005",
                "invalid channel operation arguments",
                span,
            ));
        }
        let channel = self.expression(&arguments[0], None)?;
        if name == "close" && matches!(channel.value_type, Type::AsyncStream(_) | Type::Stream(_)) {
            return Ok(Self::node(
                ExpressionKind::Builtin(Builtin::Stream(StreamOp::Close), vec![channel]),
                Type::Unit,
                span,
            ));
        }
        if name == "close" && channel.value_type == Type::Upload {
            return Ok(Self::node(
                ExpressionKind::Builtin(Builtin::Standard(StandardOp::UploadClose), vec![channel]),
                Type::Unit,
                span,
            ));
        }
        let Type::Channel(element) = &channel.value_type else {
            return Err(Diagnostic::new(
                "C005",
                "operation requires a Channel",
                span,
            ));
        };
        let (op, kind, value) = match name {
            "send" => (
                ChannelOp::Send,
                Type::Unit,
                Some(self.expression(&arguments[1], Some(element))?),
            ),
            "receive" => (
                ChannelOp::Receive,
                match element.as_ref() {
                    Type::Optional(_) => element.as_ref().clone(),
                    _ => Type::Optional(element.clone()),
                },
                None,
            ),
            "close" => (ChannelOp::Close, Type::Unit, None),
            _ => unreachable!("resolved channel operation"),
        };
        let mut values = vec![channel];
        values.extend(value);
        Ok(Self::node(
            ExpressionKind::Builtin(Builtin::Channel(op), values),
            kind,
            span,
        ))
    }

    pub(in crate::compiler::check::value) fn stream(
        &mut self,
        arguments: &[ast::Expression],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let [source] = arguments else {
            return Err(Diagnostic::new(
                "C005",
                "stream requires one List, Bytes or Channel",
                span,
            ));
        };
        let context = match expected {
            Some(Type::AsyncStream(inner))
                if matches!(source.kind, ast::ExpressionKind::List(_)) =>
            {
                Some(Type::List(inner.clone()))
            }
            _ => None,
        };
        let value = self.expression(source, context.as_ref())?;
        let inner = match &value.value_type {
            Type::List(inner) | Type::Channel(inner) => inner.clone(),
            Type::Bytes => Box::new(Type::Int),
            _ => {
                return Err(Diagnostic::new(
                    "C005",
                    "stream requires a List, Bytes or Channel",
                    span,
                ));
            }
        };
        let kind = Type::AsyncStream(inner);
        self.types.validate(&kind, span)?;
        Ok(Self::node(
            ExpressionKind::Builtin(Builtin::Stream(StreamOp::New), vec![value]),
            kind,
            span,
        ))
    }

    pub(in crate::compiler::check::value) fn ticks(
        &mut self,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if !self.types.module(span.source).bundled_library() {
            return Err(Diagnostic::new(
                "C003",
                "system primitives belong to the bundled library",
                span,
            ));
        }
        self.primitive(
            Builtin::Stream(StreamOp::Ticks),
            arguments,
            vec![Type::Int],
            Type::AsyncStream(Box::new(Type::Int)),
            span,
        )
    }
}
