//! 类型引用与字段访问沿用旧角色边界；完整路径不能绕过私有字段。

use super::Types;
use crate::compiler::model::Field;
use crate::syntax::{diagnostic::Diagnostic, source::Span};

impl Types<'_> {
    pub fn access(&self, definition: usize, span: Span) -> Result<(), Diagnostic> {
        let Some(origin) = self.definitions[definition].span else {
            return Ok(());
        };
        if self.modules[span.source].can_use_type(&self.modules[origin.source]) {
            Ok(())
        } else {
            Err(Diagnostic::new(
                "C006",
                "application role cannot access this type",
                span,
            ))
        }
    }

    pub fn field_access(
        &self,
        definition: usize,
        field: &Field,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if field.private
            && !self.modules[span.source].can_use_private(
                &self.modules[self.definitions[definition]
                    .span
                    .expect("private field has a source")
                    .source],
            )
        {
            return Err(Diagnostic::new(
                "C006",
                "field is private to its role",
                span,
            ));
        }
        Ok(())
    }
}
