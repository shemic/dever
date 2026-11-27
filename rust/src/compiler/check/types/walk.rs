//! Walk 按具体类型实参建立一个 choice，复用构造、匹配、所有权和错误检查。

use super::*;
use crate::compiler::model::{Definition, Field, Shape, Variant};
use sha2::{Digest, Sha256};

impl Types<'_> {
    pub(super) fn prepare_type(
        &mut self,
        declaration: &ast::TypeDeclaration,
    ) -> Result<(), Diagnostic> {
        let fields = match &declaration.body {
            ast::TypeBody::Record(fields) => fields.iter().collect::<Vec<_>>(),
            ast::TypeBody::Choice(variants) => variants
                .iter()
                .flat_map(|variant| &variant.fields)
                .collect(),
        };
        for field in fields {
            self.prepare_reference(&field.kind)?;
        }
        Ok(())
    }

    pub(super) fn prepare(&mut self, declaration: &ast::Declaration) -> Result<(), Diagnostic> {
        let mut references = Vec::new();
        match declaration {
            ast::Declaration::Function(function) => {
                references.extend(function.fails.as_ref());
                references.extend(
                    function
                        .inputs
                        .iter()
                        .chain(&function.outputs)
                        .map(|field| &field.kind),
                );
                let statements = match &function.body {
                    ast::Body::Statements(statements) => statements.iter().collect::<Vec<_>>(),
                    ast::Body::Flow(steps) => steps.iter().map(|step| &step.statement).collect(),
                    _ => Vec::new(),
                };
                for statement in statements {
                    if let ast::Statement::Assign {
                        kind: Some(kind), ..
                    } = statement
                    {
                        references.push(kind);
                    }
                }
            }
            ast::Declaration::Constant(value) => references.extend(value.kind.as_ref()),
            _ => {}
        }
        for reference in references {
            self.prepare_reference(reference)?;
        }
        Ok(())
    }

    fn prepare_reference(&mut self, reference: &ast::TypeRef) -> Result<(), Diagnostic> {
        for argument in &reference.arguments {
            self.prepare_reference(argument)?;
        }
        if let Some(handler) = &reference.handler {
            for field in handler.inputs.iter().chain(&handler.outputs) {
                self.prepare_reference(&field.kind)?;
            }
        }
        if reference.name == "Related" {
            let [item] = reference.arguments.as_slice() else {
                return Err(Diagnostic::new(
                    "C005",
                    "Related requires one type argument",
                    reference.span,
                ));
            };
            self.related_type(self.reference(item)?, reference.span)?;
            return Ok(());
        }
        if reference.name != "Walk" {
            return Ok(());
        }
        let [item, state] = reference.arguments.as_slice() else {
            return Err(Diagnostic::new(
                "C005",
                "Walk requires item and state types",
                reference.span,
            ));
        };
        let item = self.reference(item)?;
        let state = self.reference(state)?;
        self.validate(&item, reference.span)?;
        self.validate(&state, reference.span)?;
        let key = (item.clone(), state.clone());
        if self.walks.contains_key(&key) {
            return Ok(());
        }
        let shape = Shape::Choice(vec![
            Variant {
                name: "Next".into(),
                fields: vec![
                    Field {
                        model: None,
                        name: "item".into(),
                        kind: item.clone(),
                        range: None,
                        private: false,
                        span: reference.span,
                    },
                    Field {
                        model: None,
                        name: "next_state".into(),
                        kind: state.clone(),
                        range: None,
                        private: false,
                        span: reference.span,
                    },
                ],
                error: false,
                display_name: None,
                label: None,
            },
            Variant {
                name: "Done".into(),
                fields: Vec::new(),
                error: false,
                display_name: None,
                label: None,
            },
        ]);
        self.walks.insert(key, self.definitions.len());
        self.error_types
            .push(structure::has_errors(&shape, &self.error_types));
        let identity = format!("Walk<{},{}>", self.type_name(&item), self.type_name(&state));
        self.definitions.push(Definition {
            related: false,
            model: None,
            // 使用具体类型名称而非加载顺序编号，保持生成符号稳定。
            name: format!(
                "dever.walk.app.Step_{:x}",
                Sha256::digest(identity.as_bytes())
            ),
            shape,
            span: None,
        });
        Ok(())
    }

    pub fn walk(&self, kind: &Type) -> Option<(&Type, &Type)> {
        let Type::Named(index) = kind else {
            return None;
        };
        self.walks
            .iter()
            .find_map(|((item, state), definition)| (index == definition).then_some((item, state)))
    }

    pub(super) fn type_name(&self, kind: &Type) -> String {
        match kind {
            Type::Named(index) => self.definitions[*index].name.clone(),
            Type::List(inner) => format!("List<{}>", self.type_name(inner)),
            Type::Channel(inner) => format!("Channel<{}>", self.type_name(inner)),
            Type::AsyncStream(inner) => format!("AsyncStream<{}>", self.type_name(inner)),
            Type::Stream(inner) => format!("Stream<{}>", self.type_name(inner)),
            Type::Optional(inner) => format!("Optional<{}>", self.type_name(inner)),
            Type::Map(key, value) => {
                format!("Map<{},{}>", self.type_name(key), self.type_name(value))
            }
            Type::MapEntry(key, value) => format!(
                "MapEntry<{},{}>",
                self.type_name(key),
                self.type_name(value)
            ),
            _ => format!("{kind:?}"),
        }
    }
}
