//! 只对读取操作的 with 参数解析关联字段。
use super::*;
impl Checker<'_> {
    pub(super) fn selected_relations(
        &self,
        record: usize,
        value: &ast::Expression,
    ) -> Result<Vec<usize>, Diagnostic> {
        let ast::ExpressionKind::List(selected) = &value.kind else {
            return Err(Diagnostic::new(
                "C005",
                "with requires a direct relation list",
                value.span,
            ));
        };
        let definition = &self.types.definitions[record];
        let Shape::Record(fields) = &definition.shape else {
            unreachable!()
        };
        let model = definition.model.as_ref().unwrap();
        let mut relations = Vec::new();
        for item in selected {
            let ast::ExpressionKind::Name(name) = &item.kind else {
                return Err(Diagnostic::new(
                    "C005",
                    "with supports one explicit relation layer",
                    item.span,
                ));
            };
            let relation = model
                .relations
                .iter()
                .position(|r| &fields[r.field].name == name)
                .ok_or_else(|| Diagnostic::new("C004", "unknown Model relation", item.span))?;
            if relations.contains(&relation) {
                return Err(Diagnostic::new(
                    "C005",
                    "duplicate relation in with",
                    item.span,
                ));
            }
            relations.push(relation);
        }
        Ok(relations)
    }
}
