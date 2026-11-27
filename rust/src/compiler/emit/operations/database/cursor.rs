//! 复用执行器一次查询 size + 1 行；游标实参求值一次，仅移动实际排序字段。
use super::*;
use crate::compiler::emit::AppendCode;
impl Writer<'_> {
    pub(super) fn model_cursor(
        &mut self,
        record: usize,
        order: &[(usize, bool)],
        relations: &[usize],
        values: &[Expression],
        propagate: bool,
    ) {
        let (first, first_sqlite) = statements(&values[0]);
        let (select, sqlite) = statements(&values[1]);
        let last = values.len() - 2;
        let definition = &self.program.definitions[record];
        let Shape::Record(fields) = &definition.shape else {
            unreachable!()
        };
        let kinds = values[2..last]
            .iter()
            .map(|v| &v.value_type)
            .chain(order.iter().map(|&(i, _)| &fields[i].kind));
        let first_postgres = postgres_sql(first, &values[2..last]);
        let postgres = input::postgres_parameters(select, kinds);
        self.put("{ ");
        let prepared = self.prepare_model(&values[2..]);
        self.put("(async { ");
        self.model_database(record);
        self.put("let after = ");
        self.expression(&values[last], true);
        self.put("; let size = ");
        self.expression(&values[last + 1], false);
        self.put("; if size < 1 || size as u64 > storage.max_page_size() as u64 { return Err(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"invalid Model cursor size\")); } let limit = size.checked_add(1).ok_or_else(||dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"Model cursor size overflow\"))?; let mut parameters = vec![");
        for value in &values[2..last] {
            self.model_parameter(value);
            self.put(",");
        }
        self.put("]; let sql = match after { Some(after) => { parameters.extend([");
        for &(index, _) in order {
            let field = &fields[index];
            if let Some((p, s)) = field.model.as_ref().and_then(|m| m.decimal) {
                self.output.text.append_code(format_args!("dever_runtime::database::Parameter::Text(dever_runtime::database::scalar::decimal::parameter(after.f{index},{p},{s},storage.is_postgres())?),"));
            } else {
                self.parameter(&field.kind, &format!("after.f{index}"));
                self.put(",");
            }
        }
        self.output.text.append_code(format_args!(" ]); dever_runtime::database::Sql {{sqlite:{sqlite:?},postgres:{postgres:?}}} }}, None => dever_runtime::database::Sql {{sqlite:{first_sqlite:?},postgres:{first_postgres:?}}} }}; parameters.push(dever_runtime::database::Parameter::Integer(limit)); let executor=db_context.on(task_scope,storage).await?; let mut items=executor.query(task_scope,sql,parameters,|row| Ok({} {{",symbol(&definition.name)));
        for (index, field) in fields.iter().enumerate() {
            self.output.text.append_code(format_args!("f{index}:"));
            self.model_column(field, index);
            self.put(",");
        }
        let cursor = symbol(&format!(
            "{}.Cursor",
            definition.name.rsplit_once('.').unwrap().0
        ));
        self.put("})).await?; let has_more=items.len()>size as usize; if has_more {items.pop();}");
        self.model_relations(record, relations, "items");
        self.output.text.append_code(format_args!("let next=if has_more {{items.last().cloned()}} else {{None}}; Ok::<_,dever_runtime::database::Error>({cursor} {{ f0:items,f1:next,f2:has_more }}) }}).await.map_err(database_failure)"));
        if propagate {
            self.put("?");
        }
        self.put(" }");
        for pointer in prepared {
            self.prepared.remove(&pointer);
        }
    }
}
