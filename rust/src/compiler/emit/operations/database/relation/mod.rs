//! 每个选定关系一次批量查询，复用当前执行器；子记录的关系保持 Unloaded。
use super::definition::quote;
use super::*;
use crate::compiler::emit::AppendCode;
impl Writer<'_> {
    pub(super) fn model_relations(&mut self, record: usize, selected: &[usize], rows: &str) {
        if selected.is_empty() {
            return;
        }
        let definition = &self.program.definitions[record];
        let Shape::Record(fields) = &definition.shape else {
            unreachable!()
        };
        self.output
            .text
            .append_code(format_args!("let mut {rows}={rows};"));
        for &index in selected {
            let relation = &definition.model.as_ref().unwrap().relations[index];
            let target = &self.program.definitions[relation.target];
            let Shape::Record(target_fields) = &target.shape else {
                unreachable!()
            };
            let key = if relation.many { 0 } else { relation.key };
            let optional = matches!(fields[key].kind, Type::Optional(_));
            let Type::Named(related) = fields[relation.field].kind else {
                unreachable!()
            };
            let loaded = types::variant(self.program, related, 1);
            self.output
                .text
                .append_code(format_args!("{{ let ids={rows}.iter()."));
            if optional {
                self.output
                    .text
                    .append_code(format_args!("filter_map(|row|row.f{key}.map(|id|id.0));"));
            } else {
                self.output
                    .text
                    .append_code(format_args!("map(|row|row.f{key}.0);"));
            }
            // 一对多用父记录主键，基础查询每行唯一；多对一的外键可能重复。
            if !relation.many {
                self.put("let mut ids:Vec<_>=ids.collect(); ids.sort_unstable(); ids.dedup(); let ids=ids.into_iter();");
            }
            self.put("let parameters:Vec<_>=ids.map(dever_runtime::database::Parameter::Integer).collect();");
            let item_type = symbol(&target.name);
            self.output.text.append_code(format_args!("let mut related:std::collections::HashMap<i64,{}>=std::collections::HashMap::with_capacity(parameters.len()); if !parameters.is_empty() {{",
                if relation.many {
                    format!("Vec<{item_type}>")
                } else {
                    item_type.clone()
                }));
            let foreign = if relation.many { relation.key } else { 0 };
            let key_name = &target_fields[foreign].name;
            let columns = projection(target.columns());
            let query = if relation.many {
                format!(
                    "SELECT {columns} FROM (SELECT *,ROW_NUMBER() OVER(PARTITION BY {} ORDER BY id DESC) AS __dever_rank FROM {} WHERE {} IN ({{}})) AS related WHERE __dever_rank <= {{}} ORDER BY id DESC",
                    quote(key_name),
                    quote(&target.table()),
                    quote(key_name)
                )
            } else {
                format!(
                    "SELECT {columns} FROM {} WHERE id IN ({{}})",
                    quote(&target.table())
                )
            };
            self.put(r#"use std::fmt::Write as _; let mut placeholders=String::from("$1"); for i in 2..=parameters.len() {write!(placeholders,",${i}").expect("writing SQL to String");}"#);
            self.output.text.append_code(format_args!("let postgres=format!({query:?},placeholders{}); let sqlite=postgres.replace('$',\"?\");",if relation.many {",storage.max_page_size() as u64 + 1"}else{""}));
            self.put("let values=executor.query_owned(task_scope,dever_runtime::database::Sql {sqlite,postgres},parameters,|row|Ok(");
            self.output.text.append_code(format_args!("{item_type} {{"));
            for (field, value) in target_fields.iter().enumerate() {
                self.output.text.append_code(format_args!("f{field}:"));
                self.model_column(value, field);
                self.put(",");
            }
            self.put("})).await?; for value in values {");
            let foreign_optional = matches!(target_fields[foreign].kind, Type::Optional(_));
            let key = if foreign_optional {
                format!("value.f{foreign}.expect(\"IN excludes null foreign keys\").0")
            } else {
                format!("value.f{foreign}.0")
            };
            if relation.many {
                self.output.text.append_code(format_args!("let group=related.entry({key}).or_default();group.push(value);if group.len()>storage.max_page_size() {{return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"relation exceeds max_page_size\"));}}"));
            } else {
                self.output
                    .text
                    .append_code(format_args!("related.insert({key},value);"));
            }
            self.put("} }");
            self.output.text.append_code(format_args!(
                "for row in &mut {rows} {{row.f{}={loaded}(Box::new(",
                relation.field
            ));
            if relation.many {
                self.put("related.remove(&row.f0.0).unwrap_or_default()");
            } else {
                let key = relation.key;
                let lookup = |key: &str| {
                    format!(
                        "related.get(&{key}).cloned().ok_or_else(||dever_runtime::database::Error::new(dever_runtime::database::Kind::NotFound,\"related record not found\"))?"
                    )
                };
                if optional {
                    self.output.text.append_code(format_args!(
                        "match row.f{key} {{None=>None,Some(id)=>Some({})}}",
                        lookup("id.0")
                    ));
                } else {
                    self.put(&lookup(&format!("row.f{key}.0")));
                }
            }
            self.put("));} }");
        }
    }
}
