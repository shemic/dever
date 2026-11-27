//! 每条成功路径都必须返回、传播或明确恢复错误；读消息和覆盖变量不解除义务。

mod expression;
mod fold;
mod iteration;
mod mapping;
mod task;
mod trace;
mod walk;

use crate::compiler::model::*;
use crate::syntax::{diagnostic::Diagnostic, source::Span};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn check(
    signature: &Signature,
    locals: &[Field],
    body: &Body,
    recovery: bool,
    definitions: &[Definition],
    functions: &[Option<Function>],
    error_types: &[bool],
) -> Result<FailureSummary, Diagnostic> {
    if matches!(body, Body::Contract) {
        let mut state = State {
            locals,
            definitions,
            functions,
            error_types,
            values: Vec::new(),
            pending: BTreeSet::new(),
            interrupted: BTreeSet::new(),
            splits: BTreeMap::new(),
            next: 0,
            work: 0,
            span: signature.span,
            terminated: false,
        };
        let inputs = signature
            .inputs
            .iter()
            .map(|field| state.unknown(&field.kind, 0))
            .collect::<Result<_, _>>()?;
        let values = signature
            .outputs
            .iter()
            .map(|field| state.unknown(&field.kind, 0))
            .collect::<Result<_, _>>()?;
        return Ok(FailureSummary {
            inputs,
            output: Some(output(values)),
            interrupted: BTreeSet::new(),
        });
    }
    let mut next = 0;
    let mut input_summary: Vec<Option<ErrorValue>> = vec![None; signature.inputs.len()];
    let mut output_summary: Option<ErrorValue> = None;
    let mut interrupted = BTreeSet::new();
    let rows: Vec<(Option<&RuleRow>, Option<&Expression>)> = match body {
        Body::Contract => unreachable!(),
        Body::Statements { .. } | Body::Loop(_) => vec![(None, None)],
        Body::Dispatch(dispatch) => dispatch
            .variants
            .iter()
            .map(|v| (None, Some(&v.call)))
            .collect(),
        Body::Rule(rows) => rows.iter().map(|row| (Some(row), None)).collect(),
    };
    for (row, dispatch) in rows {
        let mut state = State {
            locals,
            definitions,
            functions,
            error_types,
            values: vec![ErrorValue::default(); locals.len()],
            pending: BTreeSet::new(),
            interrupted: BTreeSet::new(),
            splits: BTreeMap::new(),
            next,
            work: 0,
            span: signature.span,
            terminated: false,
        };
        for (input, field) in signature.inputs.iter().enumerate() {
            let mut value = state.unknown(&field.kind, 0)?;
            if let Some(row) = row {
                value = narrow(value, &field.kind, &row.facts[input]);
            }
            state.values[input] = value;
        }
        // unknown 创建的未选中变体只用于类型摘要，不在本行产生处理义务。
        state.pending = state
            .values
            .iter()
            .flat_map(|value| value.tokens.iter().copied())
            .collect();
        let output = if let Some(call) = dispatch {
            state.expression(call)?
        } else if let Some(row) = row {
            state.bind_row(row);
            let values = row
                .results
                .iter()
                .map(|value| state.expression(value))
                .collect::<Result<Vec<_>, _>>()?;
            if signature.outputs.is_empty() {
                ErrorValue::default()
            } else {
                output(values)
            }
        } else if let Body::Loop(iteration) = body {
            state.iteration(iteration, signature.outputs.len())?
        } else {
            let Body::Statements {
                statements,
                outputs,
                ..
            } = body
            else {
                unreachable!()
            };
            for statement in statements {
                if state.terminated {
                    break;
                }
                match statement {
                    Statement::Assign { local, value } => {
                        state.values[*local] = state.expression(value)?
                    }
                    Statement::Action(value) => {
                        state.expression(value)?;
                    }
                    Statement::Check { condition, .. } => {
                        state.expression(condition)?;
                    }
                    Statement::NonNull { value, local, .. } => {
                        let value = state.expression(value)?;
                        state.values[*local] = value.variants.get(&1).cloned().unwrap_or_default();
                    }
                }
            }
            output(
                outputs
                    .iter()
                    .map(|index| state.values[*index].clone())
                    .collect(),
            )
        };
        // 调用可能把同一错误细分为互斥路径；摘要必须使用执行后的身份。
        for (input, summary) in input_summary.iter_mut().enumerate() {
            let value = state.normalize(state.values[input].clone())?;
            if let Some(previous) = summary {
                previous.merge(&value);
            } else {
                *summary = Some(value);
            }
        }
        let output = state.normalize(output)?;
        state.pending = state.expand(&state.pending.clone())?;
        if !state.terminated {
            if !recovery && !output.guaranteed && !state.pending.is_subset(&output.tokens) {
                return Err(Diagnostic::new(
                    "C012",
                    "failure is not handled: return, propagate, or declare an explicit recovery",
                    row.map_or(signature.span, |row| row.span),
                ));
            }
            if let Some(previous) = &mut output_summary {
                previous.merge(&output);
            } else {
                output_summary = Some(output);
            }
        }
        interrupted.extend(state.expand(&state.interrupted.clone())?);
        next = state.next;
    }
    Ok(FailureSummary {
        inputs: input_summary
            .into_iter()
            .map(|input| input.expect("checked body has a path"))
            .collect(),
        output: output_summary,
        interrupted,
    })
}

fn output(mut values: Vec<ErrorValue>) -> ErrorValue {
    if values.len() == 1 {
        values.remove(0)
    } else {
        ErrorValue::fields(values.into_iter().enumerate())
    }
}

fn narrow(mut value: ErrorValue, kind: &Type, fact: &InputFact) -> ErrorValue {
    if let Type::Optional(inner) = kind {
        if fact.present {
            value.variants.remove(&0);
        }
        if fact.absent {
            value.variants.remove(&1);
        }
        if let Some(inner_value) = value.variants.remove(&1) {
            value.variants.insert(1, narrow(inner_value, inner, fact));
        }
        return ErrorValue::variants(value.variants);
    }
    if let Some(variants) = &fact.variants {
        value.variants.retain(|index, _| variants.contains(index));
        value = ErrorValue::variants(value.variants);
    }
    value
}

#[derive(Clone)]
struct State<'a> {
    locals: &'a [Field],
    definitions: &'a [Definition],
    error_types: &'a [bool],
    functions: &'a [Option<Function>],
    values: Vec<ErrorValue>,
    pending: BTreeSet<usize>,
    interrupted: BTreeSet<usize>,
    splits: BTreeMap<usize, BTreeSet<usize>>,
    next: usize,
    work: usize,
    span: Span,
    terminated: bool,
}

impl State<'_> {
    fn rule_value(
        &mut self,
        selectors: &[Expression],
        rows: &[RuleRow],
    ) -> Result<ErrorValue, Diagnostic> {
        let entry = self.clone();
        let obligations = self.expand(&entry.pending)?;
        let mut paths = BTreeMap::<usize, BTreeSet<usize>>::new();
        let mut result: Option<ErrorValue> = None;
        self.pending.clear();
        for row in rows {
            let mut branch = entry.clone();
            branch.next = self.next;
            branch.work = self.work;
            branch.pending.clear();
            // 同一错误在不同分支可能分别被返回、处理或遗漏，保持路径身份直到汇合。
            for &token in &obligations {
                branch.budget(0)?;
                let child = branch.token();
                paths.entry(token).or_default().insert(child);
                branch.splits.insert(token, [child].into());
            }
            for (selector, fact) in selectors.iter().zip(&row.facts) {
                let input = selector.local();
                let prior = branch.normalize(branch.values[input].clone())?;
                let selected = narrow(prior.clone(), &selector.value_type, fact);
                for excluded in prior.tokens.difference(&selected.tokens) {
                    branch.pending.remove(excluded);
                }
                branch.values[input] = selected;
            }
            branch.bind_row(row);
            let value = branch.expression(&row.results[0])?;
            if !branch.terminated {
                let value = branch.normalize(value)?;
                if let Some(prior) = &mut result {
                    prior.merge(&value);
                } else {
                    result = Some(value);
                }
                self.pending.extend(branch.expand(&branch.pending.clone())?);
            }
            self.interrupted
                .extend(branch.expand(&branch.interrupted.clone())?);
            self.splits
                .extend(branch.splits.into_iter().filter(|(id, _)| *id >= self.next));
            self.work = branch.work;
            self.next = branch.next;
        }
        self.splits.extend(paths);
        self.terminated = result.is_none();
        Ok(result.unwrap_or_default())
    }
    fn bind_row(&mut self, row: &RuleRow) {
        for present in &row.present {
            self.values[present.local] = self.values[present.input]
                .variants
                .get(&1)
                .cloned()
                .unwrap_or_default();
        }
        for binding in &row.bindings {
            let value = &self.values[binding.input];
            let value = if matches!(self.locals[binding.input].kind, Type::Optional(_)) {
                value.variants.get(&1).expect("present choice")
            } else {
                value
            };
            let mut fields = value
                .variants
                .values()
                .filter_map(|variant| variant.fields.get(&binding.field));
            let mut bound = fields.next().cloned().unwrap_or_default();
            for field in fields {
                bound.merge(field);
            }
            self.values[binding.local] = bound;
        }
    }
    fn token(&mut self) -> usize {
        let token = self.next;
        self.next += 1;
        self.pending.insert(token);
        token
    }

    fn budget(&mut self, depth: usize) -> Result<(), Diagnostic> {
        self.work += 1;
        if self.work > 1_000_000 || depth > 128 {
            return Err(Diagnostic::new(
                "C015",
                "failure structure analysis budget exceeded; handling has not been proved",
                self.span,
            ));
        }
        Ok(())
    }
}
