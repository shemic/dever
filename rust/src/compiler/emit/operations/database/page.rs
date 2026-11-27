//! 分页读取直接调用已有执行器；没有动态记录层或额外调度器。
use super::*;
use crate::compiler::emit::AppendCode;

pub(super) fn postgres_total(model: &Definition) -> String {
    let name = model.table();
    let table = definition::quote(&name);
    // PostgreSQL 的行级权限仍决定调用方能看到哪些记录。
    format!(
        "SELECT CASE WHEN pg_catalog.row_security_active('{table}'::regclass) \
         THEN (SELECT COUNT(*) FROM {table}) \
         ELSE (SELECT COALESCE(SUM(total),0)::bigint FROM _dever_model_count WHERE model='{name}') END"
    )
}

impl Writer<'_> {
    pub(super) fn model_page(
        &mut self,
        record: usize,
        relations: &[usize],
        values: &[Expression],
        propagate: bool,
        operation: DatabaseOp,
    ) {
        let (select, sqlite_select) = statements(&values[0]);
        let last = values.len() - 2;
        let select = postgres_sql(select, &values[2..last]);
        self.put("{ ");
        let prepared = self.prepare_model(&values[2..]);
        self.put("(async { ");
        self.model_database(record);
        self.put("let page = ");
        self.expression(&values[last], false);
        self.put("; let size = ");
        self.expression(&values[last + 1], false);
        self.put("; if page < 1 || size < 1 || size as u64 > storage.max_page_size() as u64 { return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"invalid Model page or size\")); } let offset = (page-1).checked_mul(size).ok_or_else(||dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"Model page offset overflow\"))?; let mut parameters=vec![");
        for value in &values[2..last] {
            self.model_parameter(value);
            self.put(",");
        }
        self.put("]; let executor=db_context.on(task_scope,storage).await?;");
        if let DatabaseOp::Page { all } = operation {
            let (count, sqlite_count) = statements(&values[1]);
            let count = if all {
                postgres_total(&self.program.definitions[record]).into()
            } else {
                postgres_sql(count, &values[2..last])
            };
            self.output.text.append_code(format_args!("let total=executor.query_one(task_scope,dever_runtime::database::Sql {{sqlite:{sqlite_count:?},postgres:{count:?}}},parameters.clone(),|row|row.get::<i64>(0)).await?.expect(\"COUNT returns one row\");"));
        }
        self.output.text.append_code(format_args!("parameters.extend([dever_runtime::database::Parameter::Integer(size),dever_runtime::database::Parameter::Integer(offset)]); let items=executor.query(task_scope,dever_runtime::database::Sql {{sqlite:{sqlite_select:?},postgres:{select:?}}},parameters,|row| Ok("));
        let definition = &self.program.definitions[record];
        let Shape::Record(fields) = &definition.shape else {
            unreachable!()
        };
        self.output
            .text
            .append_code(format_args!("{} {{", symbol(&definition.name)));
        for (index, field) in fields.iter().enumerate() {
            self.output.text.append_code(format_args!("f{index}:"));
            self.model_column(field, index);
            self.put(",");
        }
        self.put("})).await?;");
        self.model_relations(record, relations, "items");
        self.put("Ok::<_,dever_runtime::database::Error>(");
        if operation == DatabaseOp::PageItems {
            self.put("items");
        } else {
            let page = symbol(&format!(
                "{}.Page",
                definition.name.rsplit_once('.').unwrap().0
            ));
            self.output.text.append_code(format_args!("{page} {{ f0:items, f1:page, f2:size, f3:total, f4:total/size + i64::from(total%size!=0) }}"));
        }
        self.put(") }).await.map_err(database_failure)");
        if propagate {
            self.put("?");
        }
        self.put(" }");
        for pointer in prepared {
            self.prepared.remove(&pointer);
        }
    }
}
