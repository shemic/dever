//! 直接生成驱动调用；具体列读入 Model，不经 JSON 或运行时反射。
use super::*;
use crate::compiler::emit::AppendCode;
mod input;
use input::postgres_sql;
mod cursor;
mod definition;
mod job;
mod native;
mod page;
mod relation;
mod schema;
pub(crate) use schema::emit as declarations;

fn statements(value: &Expression) -> (&str, String) {
    let (postgres, sqlite) = match &value.kind {
        ExpressionKind::Text(sql) => (sql, sql),
        ExpressionKind::QuerySql { sqlite, postgres } => (postgres, sqlite),
        _ => unreachable!("compiled SQL"),
    };
    (
        postgres,
        sqlite.replace('$', "?").replace("strpos(", "instr("),
    )
}

impl Writer<'_> {
    pub(in crate::compiler::emit) fn database(
        &mut self,
        record: usize,
        _error: usize,
        operation: DatabaseOp,
        relations: &[usize],
        values: &[Expression],
        propagate: bool,
    ) {
        if matches!(operation, DatabaseOp::WaitChange | DatabaseOp::NotifyChange) {
            let ExpressionKind::Text(model) = &values[0].kind else {
                unreachable!()
            };
            self.put("{ ");
            let prepared = self.prepare_model(&values[1..]);
            self.put("(async { ");
            self.model_database(record);
            let wait = operation == DatabaseOp::WaitChange;
            let method = if wait { "wait_change" } else { "notify_change" };
            self.output.text.append_code(format_args!(
                "db_context.{method}(task_scope,storage,{model:?},"
            ));
            self.expression(&values[1], true);
            if wait {
                self.put(",");
                self.expression(&values[2], true);
            }
            self.put(").await }).await.map_err(database_failure)");
            if propagate {
                self.put("?");
            }
            self.put(" }");
            for pointer in prepared {
                self.prepared.remove(&pointer);
            }
            return;
        }
        if let DatabaseOp::Sql { index, .. } = operation {
            self.model_sql(record, index, values, propagate);
            return;
        }
        if let DatabaseOp::Cursor(order) = &operation {
            self.model_cursor(record, order, relations, values, propagate);
            return;
        }
        if matches!(operation, DatabaseOp::Page { .. } | DatabaseOp::PageItems) {
            self.model_page(record, relations, values, propagate, operation);
            return;
        }
        let (sql, sqlite) = statements(&values[0]);
        if operation == DatabaseOp::CreateMany && sql.is_empty() {
            self.put(if propagate {
                "0i64"
            } else {
                "Ok::<_,Failure>(0i64)"
            });
            return;
        }
        let postgres = if matches!(operation, DatabaseOp::Count { all: true }) {
            page::postgres_total(&self.program.definitions[record]).into()
        } else {
            postgres_sql(sql, &values[1..])
        };
        let parameters = self.temp();
        self.put("{ ");
        let prepared = self.prepare_model(&values[1..]);
        self.put("(async { ");
        self.model_database(record);
        self.output
            .text
            .append_code(format_args!("let {parameters} = vec!["));
        for (i, value) in values[1..].iter().enumerate() {
            if operation == DatabaseOp::List && i + 2 == values.len() {
                self.put("{ let limit = ");
                self.expression(value, false);
                self.put("; if limit < 1 || limit as u64 > storage.max_page_size() as u64 { return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"invalid list limit\")); } dever_runtime::database::Parameter::Integer(limit) }");
            } else {
                self.model_parameter(value);
            }
            self.put(",");
        }
        self.put("];");
        if let DatabaseOp::Update(n) | DatabaseOp::Delete(n) = operation
            && n != 0
        {
            self.output.text.append_code(format_args!("if {parameters}[..{n}].iter().all(|p| matches!(p,dever_runtime::database::Parameter::Null)) {{ return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"conditional write requires an active filter\")); }}"));
        }
        if let DatabaseOp::Upsert(keys) = operation {
            for (index, value) in values[1..=keys].iter().enumerate() {
                if matches!(value.value_type, Type::Optional(_)) {
                    self.output.text.append_code(format_args!("if matches!({parameters}[{index}],dever_runtime::database::Parameter::Null) {{ return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"upsert key cannot be null\")); }}"));
                }
            }
        }
        if operation != DatabaseOp::Stream {
            self.put("let executor = db_context.on(task_scope, storage).await?;");
        }
        if matches!(
            operation,
            DatabaseOp::Update(_) | DatabaseOp::Delete(_) | DatabaseOp::CreateMany
        ) {
            self.output.text.append_code(format_args!("let changed = executor.execute(task_scope,dever_runtime::database::Sql {{ sqlite:{sqlite:?},postgres:{postgres:?} }},{parameters}).await?; Ok::<_,dever_runtime::database::Error>(changed as i64)"));
        } else {
            let single =
                !matches!(operation, DatabaseOp::List | DatabaseOp::Stream) && relations.is_empty();
            let query = if operation == DatabaseOp::Stream {
                "db_context.stream(task_scope,storage,"
            } else if single {
                "executor.query_one(task_scope,"
            } else {
                "executor.query(task_scope,"
            };
            self.output.text.append_code(format_args!("let rows = {query}dever_runtime::database::Sql {{ sqlite:{sqlite:?},postgres:{postgres:?} }},{parameters},|row| {{ Ok("));
            if matches!(operation, DatabaseOp::Count { .. } | DatabaseOp::Exists) {
                let kind = if matches!(operation, DatabaseOp::Count { .. }) {
                    "i64"
                } else {
                    "bool"
                };
                self.output
                    .text
                    .append_code(format_args!("row.get::<{kind}>(0)?"));
            } else {
                let definition = &self.program.definitions[record];
                let Shape::Record(fields) = &definition.shape else {
                    unreachable!()
                };
                self.output
                    .text
                    .append_code(format_args!("{} {{", symbol(&definition.name)));
                for (index, field) in fields.iter().enumerate() {
                    self.output.text.append_code(format_args!("f{index}: "));
                    self.model_column(field, index);
                    self.put(",");
                }
                self.put("}");
            }
            self.put(") }).await?;");
            self.model_relations(record, relations, "rows");
            let first = if single {
                "rows"
            } else {
                "rows.into_iter().next()"
            };
            if matches!(operation, DatabaseOp::Stream | DatabaseOp::List) {
                self.put("Ok(rows)");
            } else if operation == DatabaseOp::First {
                self.output.text.append_code(format_args!("Ok({first})"));
            } else if matches!(operation, DatabaseOp::Count { .. } | DatabaseOp::Exists) {
                self.output.text.append_code(format_args!(
                    "Ok({first}.expect(\"aggregate returns one row\"))"
                ));
            } else {
                self.output.text.append_code(format_args!("{first}.ok_or_else(|| dever_runtime::database::Error::new(dever_runtime::database::Kind::NotFound,\"Model record not found\"))"));
            }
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
    fn model_database(&mut self, record: usize) {
        let binding = &self.program.definitions[record]
            .model
            .as_ref()
            .unwrap()
            .database;
        let index = self
            .program
            .databases()
            .iter()
            .position(|name| *name == binding)
            .unwrap();
        if self.program.definitions[record]
            .model
            .as_ref()
            .unwrap()
            .global
        {
            self.output.text.append_code(format_args!(
                "let storage = database.storage.global({index});"
            ));
        } else {
            self.output.text.append_code(format_args!(
                "let storage = database.storage.model({index})?;"
            ));
        }
    }
    fn parameter(&mut self, kind: &Type, value: &str) {
        let prefix = "dever_runtime::database::Parameter";
        let constructor = match kind {
            Type::Bool => "Bool",
            Type::Int | Type::ModelId(_) | Type::DateTime => "Integer",
            Type::Float => "Real",
            Type::Text | Type::Named(_) | Type::Id | Type::Date | Type::Time | Type::Json => "Text",
            Type::Bytes => "Bytes",
            Type::Uuid => "Uuid",
            Type::Optional(inner) => {
                self.output.text.append_code(format_args!(
                    "match {value} {{ None => {prefix}::Null, Some(value) => "
                ));
                self.parameter(inner, "value");
                self.put(" }");
                return;
            }
            _ => unreachable!("checked storage type"),
        };
        self.output
            .text
            .append_code(format_args!("{prefix}::{constructor}("));
        match kind {
            Type::Uuid => self.output.text.append_code(format_args!("{value}.into()")),
            Type::Json => self
                .output
                .text
                .append_code(format_args!("{value}.into_text()")),
            Type::Id => self
                .output
                .text
                .append_code(format_args!("{value}.into_text()")),
            Type::Date | Type::Time => self
                .output
                .text
                .append_code(format_args!("{value}.format()")),
            Type::ModelId(_) => self.output.text.append_code(format_args!("{value}.0")),
            Type::DateTime => self
                .output
                .text
                .append_code(format_args!("{value}.millis()")),
            // bytes 的拥有型转换直接复用独占缓冲；共享或静态输入由库处理。
            Type::Bytes => self.output.text.append_code(format_args!("{value}.into()")),
            Type::Named(index) => {
                let Shape::Choice(variants) = &self.program.definitions[*index].shape else {
                    unreachable!()
                };
                self.output
                    .text
                    .append_code(format_args!("match {value} {{"));
                for (v, variant) in variants.iter().enumerate() {
                    self.output.text.append_code(format_args!(
                        "{} => {:?}.to_owned(),",
                        types::variant(self.program, *index, v),
                        variant.name
                    ));
                }
                self.put("}");
            }
            _ => self.put(value),
        }
        self.put(")");
    }
    fn column(&mut self, kind: &Type, index: usize) {
        match kind {
            Type::ModelId(source) => self.output.text.append_code(format_args!(
                "dever_runtime::database::Id::<{source}>(row.get({index})?)"
            )),
            Type::DateTime => self.output.text.append_code(format_args!(
                "dever_runtime::value::calendar::DateTime::from_millis(row.get({index})?)"
            )),
            Type::Bytes => self.output.text.append_code(format_args!(
                "dever_runtime::Bytes::from(row.get::<Vec<u8>>({index})?)"
            )),
            Type::Named(definition) => {
                let Shape::Choice(variants) = &self.program.definitions[*definition].shape else {
                    unreachable!()
                };
                self.output.text.append_code(format_args!(
                    "match row.get::<String>({index})?.as_str() {{"
                ));
                for (v, variant) in variants.iter().enumerate() {
                    self.output.text.append_code(format_args!(
                        "{:?} => {},",
                        variant.name,
                        types::variant(self.program, *definition, v)
                    ));
                }
                self.put("_ => return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"unknown stored Model choice\")) }");
            }
            Type::Optional(inner)
                if matches!(inner.as_ref(), Type::DateTime | Type::ModelId(_)) =>
            {
                self.output
                    .text
                    .append_code(format_args!("row.get::<Option<i64>>({index})?.map("));
                if let Type::ModelId(source) = inner.as_ref() {
                    self.output
                        .text
                        .append_code(format_args!("dever_runtime::database::Id::<{source}>"));
                } else {
                    self.put("dever_runtime::value::calendar::DateTime::from_millis");
                }
                self.put(")");
            }
            Type::Optional(inner) if matches!(inner.as_ref(), Type::Named(_)) => {
                let Type::Named(definition) = inner.as_ref() else {
                    unreachable!()
                };
                let Shape::Choice(variants) = &self.program.definitions[*definition].shape else {
                    unreachable!()
                };
                self.output.text.append_code(format_args!(
                    "row.get::<Option<String>>({index})?.map(|value| match value.as_str() {{"
                ));
                for (v, variant) in variants.iter().enumerate() {
                    self.output.text.append_code(format_args!(
                        "{:?} => Ok({}),",
                        variant.name,
                        types::variant(self.program, *definition, v)
                    ));
                }
                self.put("_ => Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"unknown stored Model choice\")) }).transpose()?");
            }
            Type::Optional(inner) if matches!(inner.as_ref(), Type::Bytes) => {
                self.output.text.append_code(format_args!(
                    "row.get::<Option<Vec<u8>>>({index})?.map(dever_runtime::Bytes::from)"
                ))
            }
            _ => self
                .output
                .text
                .append_code(format_args!("row.get({index})?")),
        }
    }
}
