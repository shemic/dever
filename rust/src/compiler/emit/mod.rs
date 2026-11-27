//! 输出具体 Rust 与逐表达式来源映射；类型、调用和读取方式已经由检查器决定。

pub mod application;
mod body;
mod capture;
mod expression;
mod operations;
mod rule;
mod types;

use crate::compiler::{check::ownership, model::*};
use crate::syntax::source::{Source, Span};
use std::collections::BTreeMap;
use std::fmt::Write;

trait AppendCode {
    fn append_code(&mut self, code: std::fmt::Arguments<'_>);
}

impl AppendCode for String {
    fn append_code(&mut self, code: std::fmt::Arguments<'_>) {
        // String 本身不会写入失败；出错只能来自生成器所用的格式化实现。
        self.write_fmt(code)
            .expect("infallible Rust source formatting");
    }
}

pub struct Mapping {
    pub start: usize,
    pub end: usize,
    pub source: Span,
}

pub struct Generated {
    pub text: String,
    pub mappings: Vec<Mapping>,
}

pub fn symbol(name: &str) -> String {
    let mut result = String::from("d");
    for part in name.split('.') {
        result.append_code(format_args!("_{}_{}", part.len(), part));
    }
    result
}

pub fn emit(
    program: &Program,
    decisions: &[Ownership],
    sources: &[Source],
) -> BTreeMap<String, Generated> {
    emit_with_web(program, decisions, sources, false)
}

pub(crate) fn emit_with_web(
    program: &Program,
    decisions: &[Ownership],
    sources: &[Source],
    web: bool,
) -> BTreeMap<String, Generated> {
    let mut files = BTreeMap::new();
    let boundaries = inline_boundaries(program, decisions);
    let mut codecs = application::Codecs {
        web,
        decoded: Default::default(),
        encoded: Default::default(),
    };
    codecs.commands(program);
    let mut declarations = Generated {
        text: String::new(),
        mappings: Vec::new(),
    };
    types::declarations(program, &mut declarations.text);
    files.insert("types.rs".into(), declarations);
    for (index, function) in program.functions.iter().enumerate() {
        let scope = function.signature.name.rsplit_once('.').unwrap().0;
        let generated = files
            .entry(format!("module/{}.rs", symbol(scope)))
            .or_insert_with(|| Generated {
                text: String::new(),
                mappings: Vec::new(),
            });
        let start = generated.text.len();
        if boundaries[index] {
            generated.text.push_str("#[inline(never)]\n");
        }
        let mut writer = Writer {
            program,
            decisions,
            sources,
            index,
            output: generated,
            temporary: 0,
            decimal: false,
            filter: None,
            prepared: Default::default(),
            codecs: &mut codecs,
        };
        writer.function(function);
        let end = writer.output.text.len();
        writer.output.mappings.push(Mapping {
            start,
            end,
            source: function.signature.span,
        });
    }
    let mut text = codecs.declarations(program);
    operations::worker::declarations(program, &mut text);
    if !text.is_empty() {
        files.insert(
            "wire.rs".into(),
            Generated {
                text,
                mappings: Vec::new(),
            },
        );
    }
    if program
        .functions
        .iter()
        .any(|function| function.effects.process)
    {
        files.insert(
            "external.rs".into(),
            Generated {
                text: String::new(),
                mappings: Vec::new(),
            },
        );
    }
    let mut main = String::from(
        "#![allow(dead_code, unused_variables, unused_mut, non_snake_case, non_camel_case_types)]\nuse dever_runtime::{collection::Map, value::{FaultInfo, checked_number, decimal::Decimal, fault, int}};\n",
    );
    for path in files.keys() {
        main.append_code(format_args!("include!({path:?});\n"));
    }
    files.insert(
        "main.rs".into(),
        Generated {
            text: main,
            mappings: Vec::new(),
        },
    );
    files
}

/// 借用参数的深链保留普通函数边界，限制 LLVM 反复展开同一段函数体。
/// 短链和纯标量链不受影响；不改变优化级别、溢出语义或运行时资源责任。
fn inline_boundaries(program: &Program, decisions: &[Ownership]) -> Vec<bool> {
    const MAX_INLINE_DEPTH: usize = 8;
    let mut callees = vec![Vec::new(); program.functions.len()];
    for call in &program.calls {
        callees[call.caller].push(call.target);
    }
    let mut depths = vec![0; program.functions.len()];
    let mut boundaries = vec![false; program.functions.len()];
    for &index in &program.order {
        let function = &program.functions[index];
        if function.effects.suspends || !decisions[index].parameters.contains(&Storage::Borrowed) {
            continue;
        }
        depths[index] = callees[index]
            .iter()
            .map(|&target| depths[target])
            .max()
            .unwrap_or(0)
            + 1;
        if depths[index] >= MAX_INLINE_DEPTH {
            boundaries[index] = true;
            depths[index] = 0;
        }
    }
    boundaries
}

struct Writer<'a> {
    prepared: std::collections::HashMap<*const Expression, String>,
    filter: Option<Span>,
    codecs: &'a mut application::Codecs,
    program: &'a Program,
    decisions: &'a [Ownership],
    sources: &'a [Source],
    index: usize,
    output: &'a mut Generated,
    temporary: usize,
    decimal: bool,
}

impl Writer<'_> {
    fn put(&mut self, value: &str) {
        self.output.text.push_str(value);
    }

    fn temp(&mut self) -> String {
        let name = format!("t{}", self.temporary);
        self.temporary += 1;
        name
    }

    fn fault(&mut self, span: Span, message: &str) {
        self.put("fault(");
        self.fault_info(span, message);
        self.put(")");
    }

    fn fault_info(&mut self, span: Span, message: &str) {
        let source = &self.sources[span.source];
        let (line, column) = source.position(span.start);
        self.output.text.append_code(format_args!(
            "&FaultInfo {{ message: {message:?}, source: {:?}, line: {line}, column: {column} }}",
            source.path.to_string_lossy()
        ));
    }

    fn borrowed_value(&mut self, text: &str, kind: &Type, storage: Storage) {
        if ownership::copy(kind, self.program) || storage == Storage::Borrowed {
            self.put(text);
        } else if let Type::Optional(inner) = kind {
            self.output.text.append_code(format_args!(
                "{text}.{}()",
                if matches!(inner.as_ref(), Type::Text | Type::List(_)) {
                    "as_deref"
                } else {
                    "as_ref"
                }
            ));
        } else {
            self.output.text.append_code(format_args!("&({text})"));
        }
    }

    fn clone_borrow(&mut self, text: &str, kind: &Type) {
        match kind {
            Type::Text | Type::List(_) => self
                .output
                .text
                .append_code(format_args!("({text}).to_owned()")),
            Type::Optional(inner) => {
                self.output
                    .text
                    .append_code(format_args!("({text}).map(|value| "));
                self.clone_borrow("value", inner);
                self.put(")");
            }
            _ => self
                .output
                .text
                .append_code(format_args!("(*({text})).clone()")),
        }
    }
}
