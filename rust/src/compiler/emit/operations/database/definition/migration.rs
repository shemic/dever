//! 静态 SQL 和参数进入同一历史签名；运行时直接交给库绑定。
use super::*;
use crate::compiler::model::{ModelMigration, ModelStatement, SqlValue};

pub(super) fn emit(migrations: &[ModelMigration]) -> String {
    migrations.iter().map(|step| {
        let before = statements(&step.before);
        let after = statements(&step.after);
        let revision = format!("{:x}", Sha256::digest(format!("{:?}|{before}|{after}", step.drops).as_bytes()));
        format!("dever_runtime::database::Migration {{name:{:?},revision:{revision:?},drops:&{:?},before:&[{before}],after:&[{after}]}}", step.name, step.drops)
    }).collect::<Vec<_>>().join(",")
}

fn statements(statements: &[ModelStatement]) -> String {
    statements.iter().map(|statement| {
        let parameters = statement.parameters.iter().map(|value| {
            let value = match value {
                SqlValue::Null => "Null".into(),
                SqlValue::Bool(value) => format!("Bool({value})"),
                SqlValue::Integer(value) => format!("Integer({value})"),
                SqlValue::Real(value) => format!("Real({value:?})"),
                SqlValue::Text(value) => format!("Text({value:?}.into())"),
            };
            format!("dever_runtime::database::Parameter::{value}")
        }).collect::<Vec<_>>().join(",");
        format!("dever_runtime::database::Statement {{sql:dever_runtime::database::Sql {{sqlite:{:?},postgres:{:?}}},parameters:||Ok(vec![{parameters}])}}", statement.sqlite, statement.postgres)
    }).collect::<Vec<_>>().join(",")
}
