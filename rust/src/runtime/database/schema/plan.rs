//! 迁移只携带编译器生成的静态 DDL 和绑定函数，不引入动态业务记录。

use crate::database::{Error, Parameter, Sql};

pub struct Plan {
    pub create: Sql,
    pub indexes: Sql,
    pub postgres_columns: &'static [Column],
    pub renames: &'static [(&'static str, &'static str)],
    pub migrations: &'static [Migration],
    pub seeds: &'static [Statement],
    pub seed_revision: &'static str,
}

pub struct Migration {
    pub name: &'static str,
    pub revision: &'static str,
    pub drops: &'static [&'static str],
    pub before: &'static [Statement],
    pub after: &'static [Statement],
}

pub struct Statement {
    pub sql: Sql,
    pub parameters: fn() -> Result<Vec<Parameter>, Error>,
}

/// PostgreSQL 的目标列由编译器给出，迁移只比对 catalog，不解析 SQL 猜测类型。
pub struct Column {
    pub comment: Option<&'static str>,
    pub name: &'static str,
    pub kind: &'static str,
    pub default: Option<&'static str>,
    pub nullable: bool,
    pub generated: bool,
    /// (name, pg_constraint kind, table-constraint SQL), emitted from checked Model fields.
    pub constraints: &'static [(&'static str, &'static str, &'static str)],
}
