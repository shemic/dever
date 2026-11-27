//! 常量在编译期解析为具体标量。引用沿用角色边界，不把文件加载顺序变成初始化顺序。

mod settings;

use super::{calls, types::Types, value::Checker};
use crate::compiler::{
    model::*,
    project::{Module, Role},
};
use crate::syntax::{
    ast,
    diagnostic::Diagnostic,
    names::{self, Style},
    source::Span,
};
use std::collections::{BTreeSet, HashMap, HashSet};

pub struct Constants<'a> {
    pub settings: Vec<Setting>,
    setting_names: HashMap<String, usize>,
    pub values: Vec<Option<Constant>>,
    names: HashMap<String, usize>,
    modules: &'a [Module],
}

pub(super) fn analyze<'a>(
    declarations: &[ast::Declaration],
    modules: &'a [Module],
    types: &Types<'_>,
    calls: &calls::Calls<'_>,
) -> (Constants<'a>, Vec<Diagnostic>) {
    let setting_declarations = declarations;
    let declarations = declarations
        .iter()
        .filter_map(|item| match item {
            ast::Declaration::Constant(value) => Some(value),
            _ => None,
        })
        .collect::<Vec<_>>();
    let identities = declarations
        .iter()
        .map(|value| modules[value.span.source].qualify(&value.name))
        .collect::<Vec<_>>();
    let mut constants = Constants {
        settings: Vec::new(),
        setting_names: HashMap::new(),
        values: (0..declarations.len()).map(|_| None).collect(),
        names: HashMap::new(),
        modules,
    };
    let mut diagnostics = Vec::new();
    let mut invalid = HashSet::new();
    for (index, value) in declarations.iter().enumerate() {
        if let Some(previous) = constants.names.insert(identities[index].clone(), index) {
            let mut error = Diagnostic::new("C001", "duplicate constant", value.span);
            error
                .related
                .push((declarations[previous].span, "first declaration".into()));
            diagnostics.push(error);
            invalid.extend([previous, index]);
        }
        if calls.by_name.contains_key(&identities[index]) {
            diagnostics.push(Diagnostic::new(
                "C001",
                "constant and function cannot share a name",
                value.span,
            ));
            invalid.insert(index);
        }
    }
    diagnostics.extend(settings::analyze(
        setting_declarations,
        &mut constants,
        types,
        calls,
    ));
    let mut edges = vec![Vec::new(); declarations.len()];
    for (index, value) in declarations.iter().enumerate() {
        if let Some(path) = value.value.path()
            && let Some(&target) = constants
                .names
                .get(&modules[value.span.source].reference(&path))
        {
            edges[index].push((target, value.value.span));
            let previous = declarations[target];
            if previous.span.source == value.span.source && previous.span.start > value.span.start {
                diagnostics.push(Diagnostic::new(
                    "C004",
                    "constant must reference a preceding declaration in the same file",
                    value.value.span,
                ));
                invalid.insert(index);
            }
        }
    }
    let (order, cycle) = calls::partial_order(&edges, &identities, "cyclic constant references");
    diagnostics.extend(cycle);
    for index in order {
        if invalid.contains(&index) {
            continue;
        }
        match check(
            declarations[index],
            &identities[index],
            &constants,
            types,
            calls,
        ) {
            Ok(value) => constants.values[index] = Some(value),
            Err(error) => diagnostics.push(error),
        }
    }
    (constants, diagnostics)
}

fn check(
    declaration: &ast::Constant,
    name: &str,
    constants: &Constants<'_>,
    types: &Types<'_>,
    calls: &calls::Calls<'_>,
) -> Result<Constant, Diagnostic> {
    names::validate(&declaration.name, Style::Value, declaration.span)?;
    if !matches!(
        constants.modules[declaration.span.source].role,
        Role::App | Role::Domain | Role::Adapter
    ) {
        return Err(Diagnostic::new(
            "C003",
            "constants belong in app, domain or adapter",
            declaration.span,
        ));
    }
    let value = &declaration.value;
    let literal = matches!(value.kind, ast::ExpressionKind::Literal(_))
        || matches!(&value.kind, ast::ExpressionKind::Unary(operation, inner) if operation == "-" && matches!(inner.kind, ast::ExpressionKind::Literal(ast::Literal::Number(_))));
    if !literal && value.path().is_none() {
        return Err(Diagnostic::new(
            "C005",
            "const requires a scalar literal or a constant reference",
            value.span,
        ));
    }
    let mut checker = Checker {
        constants,
        constant_references: Vec::new(),
        test_settings: false,
        setting_references: Vec::new(),
        allow_settings: false,
        caller: 0,
        unknown_failures: false,
        types,
        calls,
        functions: &[],
        locals: Vec::new(),
        names: HashMap::new(),
        ranges: HashMap::new(),
        bools: HashMap::new(),
        variants: HashMap::new(),
        failures: BTreeSet::new(),
        contracts: HashMap::new(),
    };
    let mut value = if let Some(kind) = &declaration.kind {
        let field = ast::Field {
            modifiers: Vec::new(),
            name: declaration.name.clone(),
            kind: kind.clone(),
            private: false,
            span: declaration.span,
        };
        let fields = types.fields(&[field])?;
        checker.field_value(value, &fields[0])?
    } else {
        checker.expression(value, None)?
    };
    let kind = match &value.value_type {
        Type::Optional(inner) => inner.as_ref(),
        other => other,
    };
    let scalar = match kind {
        Type::Bool | Type::Int | Type::Float | Type::Decimal | Type::Text => true,
        Type::Named(index) => {
            matches!(&types.definitions[*index].shape, Shape::Choice(variants) if variants.iter().all(|v| v.fields.is_empty()))
        }
        _ => false,
    };
    if !scalar {
        return Err(Diagnostic::new(
            "C005",
            "const requires a concrete scalar type or a payload-free choice",
            declaration.span,
        ));
    }
    // 内部只保留已解析值；Decimal 生成固定字节，文本只读使用静态字面量。
    normalize(&mut value, declaration.value.span);
    Ok(Constant {
        name: name.into(),
        value,
        span: declaration.span,
        references: checker.constant_references,
    })
}

fn normalize(value: &mut Expression, span: Span) {
    value.span = span;
    match &mut value.kind {
        ExpressionKind::Some(inner) => normalize(inner, span),
        ExpressionKind::DecimalFromInt(inner) => {
            let ExpressionKind::Number(numeric::Number::Int(number)) = inner.kind else {
                unreachable!("constant integer")
            };
            value.kind =
                ExpressionKind::Number(numeric::Number::Decimal(dec::Decimal128::from(number)));
        }
        _ => {}
    }
}

impl Checker<'_> {
    pub(super) fn constant(
        &mut self,
        name: &str,
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let module = &self.constants.modules[span.source];
        let Some(&index) = self.constants.names.get(&module.reference(name)) else {
            return Ok(None);
        };
        let value = self.constants.values[index].as_ref().ok_or_else(|| {
            Diagnostic::new("C004", "reference depends on an invalid constant", span)
        })?;
        if !module.can_call(&self.constants.modules[value.span.source]) {
            return Err(Diagnostic::new(
                "C003",
                "application role cannot access this constant",
                span,
            ));
        }
        let kind = match &value.value.value_type {
            Type::Optional(inner) => inner.as_ref(),
            other => other,
        };
        if let Type::Named(definition) = kind {
            self.types.access(*definition, span)?;
        }
        self.constant_references.push((index, span));
        let mut expression = value.value.clone();
        normalize(&mut expression, span);
        Ok(Some(expression))
    }
}
