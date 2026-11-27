//! 静态证明后的互斥分支直接展开，末行是实际结果，不是兜底值。

use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn rules(&mut self, rows: &[RuleRow], selectors: Option<&[Expression]>) {
        let local = |column: usize| selectors.map_or(column, |values| values[column].local());
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                self.put(" else ");
            }
            if index + 1 < rows.len() {
                self.put("if ");
                for (input, condition) in row.conditions.iter().enumerate() {
                    if input > 0 {
                        self.put(" && ");
                    }
                    self.put("(");
                    for (alternative, pattern) in condition.alternatives.iter().enumerate() {
                        if alternative > 0 {
                            self.put(" || ");
                        }
                        self.pattern(pattern, input, local(input), rows);
                    }
                    self.put(")");
                }
            }
            self.put(" {\n");
            if selectors.is_none() && self.program.functions[self.index].test_trace {
                self.output
                    .text
                    .append_code(format_args!("*rule_trace=Some({index});"));
            }
            for input in 0..row.conditions.len() {
                self.payloads(local(input), &row.conditions[input], &row.bindings);
            }
            for present in &row.present {
                self.present(present);
            }
            if selectors.is_some() {
                self.expression(&row.results[0], true);
            } else {
                self.rule_result(row);
            }
            self.put("\n}");
        }
    }

    pub(super) fn present(&mut self, present: &PresentInput) {
        let Some(&access) = self.decisions[self.index].projections.get(&present.local) else {
            return;
        };
        let kind = &self.program.functions[self.index].locals[present.local].kind;
        self.output.text.append_code(format_args!(
            "let v{}: {} = match ",
            present.local,
            types::name(
                kind,
                self.decisions[self.index].locals[present.local],
                self.program
            )
        ));
        self.local(
            present.input,
            if access == Access::Move {
                Access::Move
            } else {
                Access::Borrow
            },
        );
        self.put(" { Some(value) => ");
        if access == Access::Clone {
            self.clone_borrow("value", kind);
        } else {
            self.put("value");
        }
        self.put(", None => unreachable!(\"proved present input\") };\n");
    }

    fn pattern(&mut self, pattern: &Pattern, column: usize, input: usize, rows: &[RuleRow]) {
        if matches!(pattern, Pattern::Any) {
            self.put("true");
            return;
        }
        if matches!(pattern, Pattern::Other) {
            self.put("!(false");
            for row in rows {
                for explicit in &row.conditions[column].alternatives {
                    if !matches!(explicit, Pattern::Any | Pattern::Other) {
                        self.put(" || ");
                        self.pattern(explicit, column, input, rows);
                    }
                }
            }
            self.put(")");
            return;
        }
        let kind = &self.program.functions[self.index].locals[input].kind;
        if matches!(pattern, Pattern::Null) {
            self.output
                .text
                .append_code(format_args!("v{input}.is_none()"));
            return;
        }
        if let Type::Optional(inner) = kind {
            self.local(input, Access::Borrow);
            self.put(".is_some_and(|value| ");
            self.pattern_value(pattern, "value", inner);
            self.put(")");
        } else {
            self.pattern_value(pattern, &format!("v{input}"), kind);
        }
    }

    pub(super) fn pattern_value(&mut self, pattern: &Pattern, value: &str, kind: &Type) {
        match pattern {
            Pattern::Bool(expected) => self
                .output
                .text
                .append_code(format_args!("{value} == {expected}")),
            Pattern::Text(expected) => self
                .output
                .text
                .append_code(format_args!("{value} == {expected:?}")),
            Pattern::Number(expected) => {
                self.output.text.append_code(format_args!("{value} == "));
                self.number(*expected);
            }
            Pattern::Range(range) => {
                self.output.text.append_code(format_args!("({value} >= "));
                self.number(range.minimum);
                self.output
                    .text
                    .append_code(format_args!(" && {value} <= "));
                self.number(range.maximum);
                self.put(")");
            }
            Pattern::Variant(index, _) => {
                let Type::Named(definition) = kind else {
                    unreachable!()
                };
                let Shape::Choice(variants) = &self.program.definitions[*definition].shape else {
                    unreachable!()
                };
                self.output.text.append_code(format_args!(
                    "matches!({value}, {}{} )",
                    types::variant(self.program, *definition, *index),
                    if variants[*index].fields.is_empty() {
                        ""
                    } else {
                        "(..)"
                    }
                ));
            }
            _ => unreachable!("scalar pattern"),
        }
    }

    pub(super) fn payloads(&mut self, input: usize, condition: &Condition, bindings: &[Binding]) {
        let bindings = bindings
            .iter()
            .filter(|binding| {
                binding.input == input
                    && self.decisions[self.index]
                        .projections
                        .contains_key(&binding.local)
            })
            .collect::<Vec<_>>();
        if bindings.is_empty() {
            return;
        }
        let moves = bindings
            .iter()
            .any(|binding| self.decisions[self.index].projections[&binding.local] == Access::Move);
        let input_type = &self.program.functions[self.index].locals[input].kind;
        let (kind, optional) = match input_type {
            Type::Optional(inner) => (inner.as_ref(), true),
            other => (other, false),
        };
        let Type::Named(definition) = kind else {
            unreachable!()
        };
        let Shape::Choice(variants) = &self.program.definitions[*definition].shape else {
            unreachable!()
        };
        let related = self.program.definitions[*definition].related;
        self.put("let (");
        for binding in &bindings {
            self.output
                .text
                .append_code(format_args!("v{},", binding.local));
        }
        self.put("): (");
        for binding in &bindings {
            self.put(&types::name(
                &self.program.functions[self.index].locals[binding.local].kind,
                self.decisions[self.index].locals[binding.local],
                self.program,
            ));
            self.put(",");
        }
        self.put(") = match ");
        self.local(input, if moves { Access::Move } else { Access::Borrow });
        self.put(" { ");
        for (alternative, pattern) in condition.alternatives.iter().enumerate() {
            let Pattern::Variant(index, _) = pattern else {
                unreachable!()
            };
            if alternative > 0 {
                self.put(" | ");
            }
            if optional {
                self.put("Some(");
            }
            self.put(&types::variant(self.program, *definition, *index));
            self.put("(");
            for field in 0..variants[*index].fields.len() {
                if let Some(binding) = bindings.iter().find(|binding| binding.field == field) {
                    let access = self.decisions[self.index].projections[&binding.local];
                    if moves && access == Access::Borrow {
                        self.put("ref ");
                    }
                    self.output
                        .text
                        .append_code(format_args!("p{},", binding.local));
                } else {
                    self.put("_,");
                }
            }
            self.put(")");
            if optional {
                self.put(")");
            }
        }
        self.put(" => (");
        for binding in &bindings {
            let access = self.decisions[self.index].projections[&binding.local];
            let kind = &self.program.functions[self.index].locals[binding.local].kind;
            let value = format!("p{}", binding.local);
            if related {
                match access {
                    Access::Move => self.output.text.append_code(format_args!("*{value}")),
                    Access::Clone => self
                        .output
                        .text
                        .append_code(format_args!("{value}.as_ref().clone()")),
                    Access::Borrow if matches!(kind, Type::Optional(_)) => {
                        self.borrowed_value(&format!("{value}.as_ref()"), kind, Storage::Owned)
                    }
                    Access::Borrow => self
                        .output
                        .text
                        .append_code(format_args!("{value}.as_ref()")),
                    Access::Copy => self
                        .output
                        .text
                        .append_code(format_args!("*{value}.as_ref()")),
                }
                self.put(",");
                continue;
            }
            match access {
                Access::Copy if !moves && !ownership::copy(input_type, self.program) => {
                    self.put("*");
                    self.put(&value);
                }
                Access::Clone => self
                    .output
                    .text
                    .append_code(format_args!("{value}.clone()")),
                Access::Borrow if matches!(kind, Type::Optional(_)) => {
                    self.borrowed_value(&value, kind, Storage::Owned)
                }
                _ => self.put(&value),
            }
            self.put(",");
        }
        self.put("),");
        if optional || condition.alternatives.len() < variants.len() {
            self.put("_ => unreachable!(\"proved choice variant\")");
        }
        self.put(" };\n");
    }

    fn rule_result(&mut self, row: &RuleRow) {
        let function = &self.program.functions[self.index];
        if row
            .results
            .iter()
            .any(|value| value.value_type == Type::Never)
            || function.signature.outputs.is_empty()
        {
            for value in &row.results {
                self.expression(value, false);
                self.put(";\n");
            }
            if !row
                .results
                .iter()
                .any(|value| value.value_type == Type::Never)
            {
                self.put(if function.failures.is_empty() {
                    "()"
                } else {
                    "Ok(())"
                });
            }
            return;
        }
        if !function.failures.is_empty() {
            self.put("Ok(");
        }
        if row.results.len() > 1 {
            self.output
                .text
                .append_code(format_args!("Out_{} {{", symbol(&function.signature.name)));
        }
        for (index, value) in row.results.iter().enumerate() {
            if row.results.len() > 1 {
                self.output.text.append_code(format_args!("f{index}: "));
            }
            self.expression(value, true);
            if row.results.len() > 1 {
                self.put(",");
            }
        }
        if row.results.len() > 1 {
            self.put("}");
        }
        if !function.failures.is_empty() {
            self.put(")");
        }
    }
}
