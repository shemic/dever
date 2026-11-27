//! 初始数据生成静态 INSERT SELECT；同一唯一键只补缺，历史内容由迁移器核验。
use super::*;
use crate::compiler::emit::AppendCode;

pub(super) fn emit(program: &Program, definition: &Definition) -> String {
    let fields = definition.columns();
    let mut statements = String::new();
    let table = quote(&definition.table());
    for seed in &definition.model.as_ref().unwrap().seeds {
        let generated = fields
            .iter()
            .enumerate()
            .filter(|(_, f)| f.model.as_ref().is_some_and(|m| m.generated))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let names = std::iter::once("\"created_at\"".into())
            .chain(seed.values.iter().map(|(i, _)| quote(&fields[*i].name)))
            .chain(generated.iter().map(|i| quote(&fields[*i].name)))
            .collect::<Vec<_>>()
            .join(",");
        let sql = |postgres| {
            let mut values = vec!["$1".into()];
            values.extend(
                seed.values
                    .iter()
                    .map(|(i, v)| literal(v, &fields[*i], program, postgres)),
            );
            values.extend((0..generated.len()).map(|i| format!("{}{}", '$', i + 2)));
            let predicate = seed
                .key
                .iter()
                .map(|key| {
                    let value = &seed.values.iter().find(|(i, _)| i == key).unwrap().1;
                    format!(
                        "{}={}",
                        quote(&fields[*key].name),
                        literal(value, &fields[*key], program, postgres)
                    )
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            format!(
                "INSERT INTO {table} ({names}) SELECT {} WHERE NOT EXISTS(SELECT 1 FROM {table} WHERE {predicate})",
                values.join(",")
            )
        };
        let parameters = std::iter::once("dever_runtime::database::Parameter::Integer(dever_runtime::value::calendar::DateTime::now().map_err(|message|dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,message))?.millis())")
            .chain(generated.iter().map(|_|"dever_runtime::database::Parameter::Uuid(dever_runtime::database::scalar::generated_uuid()?)")).collect::<Vec<_>>().join(",");
        statements.append_code(format_args!("dever_runtime::database::Statement {{sql:dever_runtime::database::Sql {{sqlite:{:?},postgres:{:?}}},parameters:||Ok(vec![{parameters}]) }},",sql(false),sql(true)));
    }
    statements
}
