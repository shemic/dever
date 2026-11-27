//! 索引和外键在 Model 声明处绑定；跨物理库引用在生成 SQL 前拒绝。
use super::*;

impl Types<'_> {
    pub(in crate::compiler::check::types) fn model_constraints(
        &mut self,
        declarations: &[ast::Declaration],
    ) -> Vec<Diagnostic> {
        let mut errors = Vec::new();
        for declaration in declarations {
            let ast::Declaration::Index {
                unique,
                fields: names,
                span,
            } = declaration
            else {
                continue;
            };
            let Some((_, record)) = self.models.get(&self.modules[span.source].identity()) else {
                errors.push(Diagnostic::new(
                    "C005",
                    "index requires a primary Model in the same file",
                    *span,
                ));
                continue;
            };
            let definition = &mut self.definitions[self.names[record]];
            let Shape::Record(fields) = &definition.shape else {
                unreachable!()
            };
            let positions = names
                .iter()
                .map(|name| fields.iter().position(|f| f.name == *name))
                .collect::<Option<Vec<_>>>();
            let Some(positions) = positions else {
                errors.push(Diagnostic::new(
                    "C005",
                    "index contains an unknown Model field",
                    *span,
                ));
                continue;
            };
            if positions.iter().collect::<HashSet<_>>().len() != positions.len() {
                errors.push(Diagnostic::new(
                    "C005",
                    "duplicate field in Model index",
                    *span,
                ));
                continue;
            }
            let model = definition.model.as_mut().unwrap();
            if model.indexes.iter().any(|index| index.fields == positions) {
                errors.push(Diagnostic::new("C005", "duplicate Model index", *span));
                continue;
            }
            model.indexes.push(model::ModelIndex {
                unique: *unique,
                fields: positions,
            });
        }
        for definition in &mut self.definitions {
            let Some(model) = &mut definition.model else {
                continue;
            };
            let Shape::Record(fields) = &definition.shape else {
                unreachable!()
            };
            if let (Some(owner), Some(search)) = (
                fields
                    .iter()
                    .position(|f| f.model.as_ref().is_some_and(|m| m.owner.is_some())),
                fields
                    .iter()
                    .position(|f| f.model.as_ref().is_some_and(|m| m.search.is_some())),
            ) {
                let positions = vec![owner, search];
                if !model.indexes.iter().any(|index| index.fields == positions) {
                    model.indexes.push(model::ModelIndex {
                        unique: false,
                        fields: positions,
                    });
                }
            }
        }
        let sources = self
            .definitions
            .iter()
            .enumerate()
            .filter(|(_, d)| d.model.is_some())
            .map(|(index, d)| (d.span.unwrap().source, index))
            .collect::<HashMap<_, _>>();
        let mut edges = vec![Vec::new(); self.definitions.len()];
        for (index, definition) in self.definitions.iter().enumerate() {
            let Some(model) = &definition.model else {
                continue;
            };
            let Shape::Record(fields) = &definition.shape else {
                unreachable!()
            };
            let mut renamed = HashSet::new();
            for field in fields {
                if let Some(previous) = field.model.as_ref().and_then(|m| m.previous.as_ref())
                    && (fields.iter().any(|f| f.name == *previous) || !renamed.insert(previous))
                {
                    errors.push(Diagnostic::new(
                        "C005",
                        "from source must be removed and used by one target column",
                        field.span,
                    ));
                }
            }
            for field in fields.iter().skip(2) {
                let kind = match &field.kind {
                    Type::Optional(inner) => inner.as_ref(),
                    kind => kind,
                };
                let Type::ModelId(source) = kind else {
                    continue;
                };
                // 错误的目标定义已由类型检查报告，不制造替代 Model。
                let Some(&target) = sources.get(source) else {
                    continue;
                };
                let binding = self.definitions[target].model.as_ref().unwrap();
                if field.model.as_ref().is_some_and(|m| m.owner.is_some()) {
                    // 身份在控制库验证；租户物理库不能建立指向控制库的外键。
                    if !binding.global {
                        errors.push(Diagnostic::new(
                            "C014",
                            "owner must reference a global identity Model",
                            field.span,
                        ));
                    }
                    continue;
                }
                let same_storage =
                    model.database == binding.database && model.global == binding.global;
                if field.model.as_ref().is_some_and(|m| m.external) {
                    if same_storage || !binding.global {
                        errors.push(Diagnostic::new(
                            "C005",
                            "external requires a global data ID in another storage",
                            field.span,
                        ));
                    }
                    continue;
                }
                if !same_storage {
                    errors.push(Diagnostic::new(
                        "C005",
                        "foreign keys must share database and global/tenant storage",
                        field.span,
                    ));
                }
                if target != index {
                    edges[index].push((target, field.span));
                }
            }
        }
        let names = self
            .definitions
            .iter()
            .map(|d| d.name.clone())
            .collect::<Vec<_>>();
        let (order, cycle) = crate::compiler::check::calls::partial_order(
            &edges,
            &names,
            "cyclic Model foreign keys are not supported by PostgreSQL",
        );
        errors.extend(cycle);
        for (order, index) in order.into_iter().enumerate() {
            if let Some(model) = &mut self.definitions[index].model {
                model.order = order;
            }
        }
        errors
    }
}
