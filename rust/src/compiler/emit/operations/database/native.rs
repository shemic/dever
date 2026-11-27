//! 两方言 SQL 直接交给同一 Executor；不替换原文中的占位符或引号。
use super::*;
use crate::compiler::emit::AppendCode;
impl Writer<'_> {
    pub(super) fn model_sql(
        &mut self,
        record: usize,
        index: usize,
        values: &[Expression],
        propagate: bool,
    ) {
        let query = &self.program.definitions[record].model.as_ref().unwrap().sql[index];
        self.put("{ ");
        let prepared = self.prepare_model(values);
        self.put("(async { ");
        self.model_database(record);
        self.put("let parameters=vec![");
        for (value, field) in values.iter().zip(&query.inputs) {
            if let Some((precision, scale)) = field.model.as_ref().and_then(|m| m.decimal) {
                self.put("{ let value = ");
                self.expression(value, true);
                self.put(";");
                let optional = matches!(field.kind, Type::Optional(_));
                if optional {
                    self.put("match value { None=>dever_runtime::database::Parameter::Null, Some(value)=>");
                }
                self.output.text.append_code(format_args!("dever_runtime::database::Parameter::Text(dever_runtime::database::scalar::decimal::parameter(value,{precision},{scale},storage.is_postgres())?)"));
                if optional {
                    self.put(" }");
                }
                self.put(" }");
            } else {
                self.model_parameter(value);
            }
            self.put(",");
        }
        self.put("];let limit=");
        self.put(if matches!(query.output, Type::List(_)) {
            "storage.max_page_size()"
        } else {
            "1usize"
        });
        self.put(
            ";let mut rows_seen=0usize;let executor=db_context.on(task_scope,storage).await?;",
        );
        self.output.text.append_code(format_args!("let rows=executor.query(task_scope,dever_runtime::database::Sql {{sqlite:{:?},postgres:{:?}}},parameters,move |row| {{ if rows_seen==limit {{ return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"SQL result exceeds its row limit\")); }} rows_seen+=1; Ok(",query.sqlite,query.postgres));
        let definition = &self.program.definitions[query.record];
        let Shape::Record(fields) = &definition.shape else {
            unreachable!()
        };
        self.output
            .text
            .append_code(format_args!("{} {{", symbol(&definition.name)));
        for (position, field) in fields.iter().enumerate() {
            self.output.text.append_code(format_args!(
                "f{position}: {{ let value: {} = ",
                types::name(&field.kind, Storage::Owned, self.program)
            ));
            self.model_column(field, position);
            self.put(";");
            // 自定义 SQL 的计算结果不继承数据库列约束，在结果边界建立一次保证。
            self.model_input(query.record, position, false, None);
            let id = match &field.kind {
                Type::Optional(inner) => matches!(inner.as_ref(), Type::ModelId(_)),
                kind => matches!(kind, Type::ModelId(_)),
            };
            if id {
                let invalid = if matches!(field.kind, Type::Optional(_)) {
                    "value.as_ref().is_some_and(|v|v.0<=0)"
                } else {
                    "value.0<=0"
                };
                self.output.text.append_code(format_args!("if {invalid} {{ return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"SQL returned a nonpositive Model ID\")); }}"));
            }
            self.put("value },");
        }
        self.put("}) }).await?;");
        match query.output {
            Type::List(_) => self.put("Ok(rows)"),
            Type::Optional(_) => self.put("Ok(rows.into_iter().next())"),
            _ => self.put("rows.into_iter().next().ok_or_else(||dever_runtime::database::Error::new(dever_runtime::database::Kind::NotFound,\"SQL record not found\"))"),
        }
        self.put(" }).await.map_err(database_failure)");
        if propagate {
            self.put("?");
        }
        self.put(" }");
        for pointer in prepared {
            self.prepared.remove(&pointer);
        }
    }
}
