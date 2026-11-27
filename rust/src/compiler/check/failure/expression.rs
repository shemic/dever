//! 仅真正返回或处理的值转移义务；短路右侧不能替左侧路径处理错误。

use super::*;

impl State<'_> {
    pub(super) fn expression(&mut self, expression: &Expression) -> Result<ErrorValue, Diagnostic> {
        self.budget(0)?;
        use ExpressionKind::*;
        let value = match &expression.kind {
            Rule { selectors, rows } => self.rule_value(selectors, rows)?,
            Loop(l) => self.iteration(l, 1)?,
            Variable(local) => self.values[*local].clone(),
            Number(_)
            | Text(_)
            | QuerySql { .. }
            | JsonLiteral { .. }
            | Bool(_)
            | Null
            | ApiError(_)
            | Setting(_) => ErrorValue::default(),
            Field(base, field) => self
                .expression(base)?
                .fields
                .remove(field)
                .unwrap_or_default(),
            Some(value) => ErrorValue::variants([(1, self.expression(value)?)]),
            Record(_, fields) => ErrorValue::fields(
                fields
                    .iter()
                    .map(|(index, value)| Ok((*index, self.expression(value)?)))
                    .collect::<Result<Vec<_>, Diagnostic>>()?,
            ),
            Variant(definition, variant, fields) => {
                let fields = ErrorValue::fields(
                    fields
                        .iter()
                        .enumerate()
                        .map(|(index, value)| Ok((index, self.expression(value)?)))
                        .collect::<Result<Vec<_>, Diagnostic>>()?,
                );
                ErrorValue::variants([(*variant, self.variant(*definition, *variant, fields))])
            }
            List(values) => ErrorValue::sequence(ErrorSequence::Known(
                values
                    .iter()
                    .map(|value| self.expression(value))
                    .collect::<Result<_, _>>()?,
            )),
            Map {
                entries: values, ..
            } => ErrorValue::sequence(ErrorSequence::Known(
                values
                    .iter()
                    .map(|(key, value)| {
                        Ok(ErrorValue::fields([
                            (0, self.expression(key)?),
                            (1, self.expression(value)?),
                        ]))
                    })
                    .collect::<Result<_, Diagnostic>>()?,
            )),
            UpdateField(base, field, value) => {
                let mut base = self.expression(base)?;
                base.fields.insert(*field, self.expression(value)?);
                ErrorValue::fields(base.fields)
            }
            Unary(_, value) | DecimalFromInt(value) => {
                self.expression(value)?;
                ErrorValue::default()
            }
            Binary(operation, left, right) => {
                self.expression(left)?;
                let short = matches!(operation, super::Binary::And | super::Binary::Or);
                let skip = matches!(
                    (operation, left.known_bool),
                    (super::Binary::And, std::option::Option::Some(false))
                        | (super::Binary::Or, std::option::Option::Some(true))
                );
                if !skip {
                    let before = self.pending.clone();
                    let was_terminated = self.terminated;
                    self.expression(right)?;
                    if short && left.known_bool.is_none() {
                        self.pending.extend(before);
                        self.terminated = was_terminated;
                    }
                }
                ErrorValue::default()
            }
            Call(target, arguments) => self.call(*target, arguments, false)?,
            Capture(capture) => {
                let (success, outputs, can_succeed, unknown_failures) = match &capture.call.kind {
                    Call(target, arguments) => {
                        let success = self.call(*target, arguments, true)?;
                        let function = self.functions[*target].as_ref().expect("checked callee");
                        (
                            success,
                            function.signature.outputs.len(),
                            function.failure_summary.output.is_some(),
                            function.unknown_failures,
                        )
                    }
                    Builtin(super::Builtin::Task(operation), arguments) => {
                        let success = self.task(*operation, arguments, true)?;
                        let targets = operation.targets(arguments);
                        let outputs = operation.output_target().map_or(0, |target| {
                            self.functions[target]
                                .as_ref()
                                .unwrap()
                                .signature
                                .outputs
                                .len()
                        });
                        let unknown = targets.iter().any(|target| {
                            self.functions[*target].as_ref().unwrap().unknown_failures
                        });
                        (
                            success,
                            outputs,
                            capture.call.value_type != Type::Never,
                            unknown,
                        )
                    }
                    Builtin(
                        super::Builtin::Json(JsonOp::Decode(_))
                        | super::Builtin::Database { .. }
                        | super::Builtin::Enqueue { .. }
                        | super::Builtin::JobStates { .. },
                        arguments,
                    ) => {
                        for argument in arguments {
                            self.expression(argument)?;
                        }
                        (ErrorValue::default(), 1, true, false)
                    }
                    _ => unreachable!("checked captured call"),
                };
                let mut variants = BTreeMap::new();
                if can_succeed {
                    let fields = match outputs {
                        0 => ErrorValue::default(),
                        1 => ErrorValue::fields([(0, success)]),
                        _ => success,
                    };
                    variants.insert(capture.success, fields);
                }
                // 原型没有具体失败集合，按接收 choice 保留所有错误义务；具体绑定仍逐项核对。
                if unknown_failures {
                    let Shape::Choice(choices) = &self.definitions[capture.definition].shape else {
                        unreachable!()
                    };
                    for index in (0..choices.len()).filter(|index| choices[*index].error) {
                        variants.insert(index, self.unknown_variant(capture.definition, index, 0)?);
                    }
                }
                for (_, variant, _) in &capture.errors {
                    if let std::collections::btree_map::Entry::Vacant(entry) =
                        variants.entry(*variant)
                    {
                        entry.insert(self.unknown_variant(capture.definition, *variant, 0)?);
                    }
                }
                ErrorValue::variants(variants)
            }
            Fail(value) => {
                self.expression(value)?;
                self.terminated = true;
                ErrorValue::default()
            }
            Builtin(operation, arguments) => {
                self.builtin(operation.clone(), arguments, expression)?
            }
        };
        self.normalize(value)
    }

    fn call(
        &mut self,
        target: usize,
        arguments: &[Expression],
        captured: bool,
    ) -> Result<ErrorValue, Diagnostic> {
        let values = arguments
            .iter()
            .map(|value| self.expression(value))
            .collect::<Result<Vec<_>, _>>()?;
        self.call_values(target, &values, captured)
    }

    pub(super) fn call_values(
        &mut self,
        target: usize,
        values: &[ErrorValue],
        captured: bool,
    ) -> Result<ErrorValue, Diagnostic> {
        let function = self.functions[target].as_ref().expect("checked callee");
        let mut mapping = BTreeMap::new();
        let mut positions = BTreeMap::new();
        if let Some(output) = &function.failure_summary.output {
            self.positions(output, &mut 0, &mut positions)?;
        }
        for (template, value) in function.failure_summary.inputs.iter().zip(values) {
            self.bind(template, value, &mut mapping, &positions)?;
        }
        self.pending = self.expand(&self.pending.clone())?;
        let interrupted = function
            .failure_summary
            .interrupted
            .iter()
            .flat_map(|token| mapping.get(token).into_iter().flatten().copied())
            .collect();
        let interrupted = self.expand(&interrupted)?;
        if !captured && !interrupted.is_empty() {
            self.interrupted.extend(&self.pending);
        }
        for value in values {
            let tokens = self.expand(&value.tokens)?;
            self.pending.retain(|token| !tokens.contains(token));
        }
        if captured {
            self.pending.extend(interrupted);
        }
        for tokens in mapping.values_mut() {
            *tokens = self.expand(tokens)?;
        }
        match &function.failure_summary.output {
            Some(output) => self.instantiate(output, &mut mapping, 0),
            None => {
                self.terminated |= !captured;
                Ok(ErrorValue::default())
            }
        }
    }

    fn builtin(
        &mut self,
        operation: Builtin,
        arguments: &[Expression],
        expression: &Expression,
    ) -> Result<ErrorValue, Diagnostic> {
        if let Builtin::Task(operation) = operation {
            return self.task(operation, arguments, false);
        }
        let mut values = arguments
            .iter()
            .map(|value| self.expression(value))
            .collect::<Result<Vec<_>, _>>()?;
        if let Builtin::Stream(operation) = operation {
            return if operation == StreamOp::New && matches!(arguments[0].value_type, Type::List(_))
            {
                Ok(values.remove(0))
            } else {
                self.unknown(&expression.value_type, 0)
            };
        }
        if operation == Builtin::Standard(StandardOp::HttpOpenStream) {
            let output = self.unknown(&expression.value_type, 0)?;
            // 协议边界接管上传源：已读取的失败转换到打开结果或响应流，
            // 调用方仍须处理返回错误，不能因跨过系统操作就清空义务。
            for token in &values[1].tokens {
                self.splits.insert(*token, output.tokens.clone());
            }
            return Ok(output);
        }
        if matches!(operation, Builtin::Worker { .. }) {
            return Ok(ErrorValue::default());
        }
        if matches!(
            operation,
            Builtin::Json(_)
                | Builtin::Calendar(_)
                | Builtin::Clock(_)
                | Builtin::Channel(_)
                | Builtin::Standard(_)
                | Builtin::Database { .. }
                | Builtin::Enqueue { .. }
                | super::Builtin::JobStates { .. }
                | Builtin::Command { .. }
                | Builtin::Request(_)
                | Builtin::Test(_)
                | Builtin::Identity(_)
                | Builtin::Authorization(_)
                | Builtin::Session(_)
                | Builtin::ModelInput { .. }
                | Builtin::ModelUuid
                | Builtin::ModelNow
        ) {
            return self.unknown(&expression.value_type, 0);
        }
        let collection = values.remove(0);
        match operation {
            Builtin::Request(_)
            | Builtin::Test(_)
            | Builtin::Identity(_)
            | Builtin::Authorization(_)
            | Builtin::Session(_)
            | Builtin::Database { .. }
            | Builtin::Enqueue { .. }
            | super::Builtin::JobStates { .. }
            | Builtin::Command { .. }
            | Builtin::Worker { .. }
            | Builtin::ModelInput { .. }
            | Builtin::ModelUuid
            | Builtin::ModelNow
            | Builtin::Task(_)
            | Builtin::Json(_)
            | Builtin::Calendar(_)
            | Builtin::Clock(_)
            | Builtin::Standard(_)
            | Builtin::Channel(_) => {
                unreachable!("library result handled above")
            }
            Builtin::Stream(_)
            | Builtin::Length
            | Builtin::Contains
            | Builtin::BytesFromText
            | Builtin::BytesAt
            | Builtin::BytesConcat => Ok(ErrorValue::default()),
            Builtin::BytesFromBase64
            | Builtin::BytesToText
            | Builtin::BytesFromInts
            | Builtin::BytesSlice => self.unknown(&expression.value_type, 0),
            Builtin::Entries => Ok(collection),
            Builtin::Remove => {
                if matches!(&collection.sequence, Some(ErrorSequence::Known(items)) if items.is_empty())
                {
                    Ok(collection)
                } else {
                    // 删除可能丢掉错误；剩余结果不能替原集合解除处理义务。
                    self.unknown(&expression.value_type, 0)
                }
            }
            Builtin::Put => {
                let entry = ErrorValue::fields(values.into_iter().enumerate());
                if matches!(&collection.sequence, Some(ErrorSequence::Known(items)) if items.is_empty())
                {
                    return Ok(ErrorValue::sequence(ErrorSequence::Known(vec![entry])));
                }
                let mut output = self.unknown(&expression.value_type, 0)?;
                let mut element = output
                    .sequence
                    .take()
                    .expect("Map failure summary")
                    .element();
                element.merge(&entry);
                output = ErrorValue::sequence(ErrorSequence::Unknown(Box::new(element)));
                output.guaranteed = entry.guaranteed;
                Ok(output)
            }
            Builtin::Append => {
                let next = values.remove(0);
                let sequence = match collection.sequence {
                    Some(ErrorSequence::Known(mut values)) => {
                        values.push(next);
                        ErrorSequence::Known(values)
                    }
                    Some(ErrorSequence::Unknown(mut value)) => {
                        value.merge(&next);
                        ErrorSequence::Unknown(value)
                    }
                    // 不含错误的记录不建立字段树，其集合字段也没有错误摘要。
                    None => return Ok(ErrorValue::default()),
                };
                Ok(ErrorValue::sequence(sequence))
            }
            Builtin::Get => {
                if let (
                    Some(ErrorSequence::Known(values)),
                    ExpressionKind::Number(numeric::Number::Int(index)),
                ) = (&collection.sequence, &arguments[1].kind)
                    && matches!(arguments[0].value_type, Type::List(_))
                {
                    return Ok(
                        match usize::try_from(*index)
                            .ok()
                            .and_then(|index| values.get(index))
                        {
                            Some(value) if matches!(&arguments[0].value_type, Type::List(element) if matches!(element.as_ref(), Type::Optional(_))) => {
                                value.clone()
                            }
                            Some(value) => ErrorValue::variants([(1, value.clone())]),
                            None => ErrorValue::default(),
                        },
                    );
                }
                // 未知下标只取一个元素，不能借此解除整个集合中尚未处理的错误。
                self.unknown(&expression.value_type, 0)
            }
        }
    }
}
