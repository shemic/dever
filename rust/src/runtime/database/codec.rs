//! SQL 是编译期确定的双方言文本；参数和列直接交给驱动，不把记录转成 JSON。
use super::Error;
use deadpool_sqlite::rusqlite::{self, types::ToSqlOutput};
#[cfg(test)]
#[path = "../../../../test/rust/runtime/database/uuid.rs"]
mod tests;

#[derive(Clone, Copy, Debug)]
pub struct Sql<Text = &'static str> {
    pub sqlite: Text,
    pub postgres: Text,
}
impl Sql {
    pub const fn same(sql: &'static str) -> Self {
        Self {
            sqlite: sql,
            postgres: sql,
        }
    }
}
impl From<&'static str> for Sql {
    fn from(sql: &'static str) -> Self {
        Self::same(sql)
    }
}

#[derive(Clone, Debug)]
pub enum Parameter {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    Text(String),
    Bytes(Vec<u8>),
    Uuid(uuid::Uuid),
}
impl rusqlite::ToSql for Parameter {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        use rusqlite::types::Value;
        Ok(match self {
            Self::Null => ToSqlOutput::Owned(Value::Null),
            Self::Bool(value) => ToSqlOutput::Owned(Value::Integer(i64::from(*value))),
            Self::Integer(value) => ToSqlOutput::Owned(Value::Integer(*value)),
            Self::Real(value) => ToSqlOutput::Owned(Value::Real(*value)),
            Self::Text(value) => ToSqlOutput::Borrowed(value.as_str().into()),
            Self::Bytes(value) => ToSqlOutput::Borrowed(value.as_slice().into()),
            Self::Uuid(value) => ToSqlOutput::Borrowed(value.as_bytes().as_slice().into()),
        })
    }
}
#[cfg(feature = "postgres")]
impl tokio_postgres::types::ToSql for Parameter {
    fn to_sql(
        &self,
        kind: &tokio_postgres::types::Type,
        out: &mut bytes::BytesMut,
    ) -> Result<tokio_postgres::types::IsNull, Box<dyn std::error::Error + Send + Sync>> {
        // checked 调用让驱动报告真实类型不匹配，不能按输入内容猜测存储类型。
        match self {
            Self::Null => Ok(tokio_postgres::types::IsNull::Yes),
            Self::Bool(value) => value.to_sql_checked(kind, out),
            Self::Integer(value) => value.to_sql_checked(kind, out),
            Self::Real(value) => value.to_sql_checked(kind, out),
            Self::Text(value) => value.to_sql_checked(kind, out),
            Self::Bytes(value) => value.to_sql_checked(kind, out),
            Self::Uuid(value) => value.to_sql_checked(kind, out),
        }
    }
    fn accepts(_: &tokio_postgres::types::Type) -> bool {
        true
    }
    tokio_postgres::types::to_sql_checked!();
}

pub enum Row<'a> {
    Sqlite(&'a rusqlite::Row<'a>),
    #[cfg(feature = "postgres")]
    Postgres(&'a tokio_postgres::Row),
}
pub trait ColumnValue: Sized {
    fn read(row: &Row<'_>, index: usize) -> Result<Self, Error>;
}
macro_rules! column {
    ($($kind:ty),+ $(,)?) => {$(
        impl ColumnValue for $kind {
            fn read(row: &Row<'_>, index: usize) -> Result<Self, Error> {
                match row {
                    Row::Sqlite(row) => row.get(index).map_err(Into::into),
                    #[cfg(feature = "postgres")]
                    Row::Postgres(row) => row.try_get(index).map_err(Into::into),
                }
            }
        }
    )+};
}
column!(
    bool,
    i64,
    f64,
    String,
    Vec<u8>,
    Option<bool>,
    Option<i64>,
    Option<f64>,
    Option<String>,
    Option<Vec<u8>>
);
impl Row<'_> {
    pub fn get<T: ColumnValue>(&self, index: usize) -> Result<T, Error> {
        T::read(self, index)
    }
}

impl ColumnValue for crate::wire::json::Json {
    fn read(row: &Row<'_>, index: usize) -> Result<Self, Error> {
        Self::from_text(row.get(index)?)
            .map_err(|message| Error::new(super::Kind::InvalidData, message))
    }
}
impl ColumnValue for Option<crate::wire::json::Json> {
    fn read(row: &Row<'_>, index: usize) -> Result<Self, Error> {
        row.get::<Option<String>>(index)?
            .map(|text| {
                crate::wire::json::Json::from_text(text)
                    .map_err(|message| Error::new(super::Kind::InvalidData, message))
            })
            .transpose()
    }
}

impl ColumnValue for crate::value::Id {
    fn read(row: &Row<'_>, index: usize) -> Result<Self, Error> {
        row.get::<String>(index).map(Into::into)
    }
}
impl ColumnValue for Option<crate::value::Id> {
    fn read(row: &Row<'_>, index: usize) -> Result<Self, Error> {
        row.get::<Option<String>>(index).map(|v| v.map(Into::into))
    }
}
macro_rules! calendar_column {
    ($($kind:ty),+) => {$(
        impl ColumnValue for $kind {
            fn read(row:&Row<'_>,index:usize)->Result<Self,Error> {
                <$kind>::parse(&row.get::<String>(index)?).map_err(|message|Error::new(super::Kind::InvalidData,message))
            }
        }
        impl ColumnValue for Option<$kind> {
            fn read(row:&Row<'_>,index:usize)->Result<Self,Error> {
                row.get::<Option<String>>(index)?.map(|v|<$kind>::parse(&v).map_err(|message|Error::new(super::Kind::InvalidData,message))).transpose()
            }
        }
    )+};
}
calendar_column!(
    crate::value::decimal::Decimal,
    crate::value::calendar::Date,
    crate::value::calendar::Time
);
impl ColumnValue for Option<crate::value::uuid::Uuid> {
    fn read(row: &Row<'_>, index: usize) -> Result<Self, Error> {
        match row {
            // 驱动直接验证并读取固定数组，无需先分配 Vec 再检查长度。
            Row::Sqlite(row) => Ok(row
                .get::<_, Option<[u8; 16]>>(index)?
                .map(|bytes| uuid::Uuid::from_bytes(bytes).into())),
            #[cfg(feature = "postgres")]
            Row::Postgres(row) => Ok(row.try_get::<_, Option<uuid::Uuid>>(index)?.map(Into::into)),
        }
    }
}
impl ColumnValue for crate::value::uuid::Uuid {
    fn read(row: &Row<'_>, index: usize) -> Result<Self, Error> {
        match row {
            Row::Sqlite(row) => Ok(uuid::Uuid::from_bytes(row.get::<_, [u8; 16]>(index)?).into()),
            #[cfg(feature = "postgres")]
            Row::Postgres(_) => <Option<Self>>::read(row, index)?
                .ok_or_else(|| Error::new(super::Kind::InvalidData, "stored UUID cannot be null")),
        }
    }
}
