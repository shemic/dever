//! Model 的执行边界：具体记录直接解码，数据库与事务没有动态业务对象。
mod change;
mod codec;
pub mod config;
mod context;
mod error;
mod executor;
pub mod scalar;
mod schema;
pub use schema::{Column, Migration, Plan, Statement};
#[cfg(feature = "postgres")]
mod postgres;
mod sqlite;
pub use codec::{ColumnValue, Parameter, Row, Sql};
pub use context::Context;
pub use error::{Error, Kind};
pub use executor::Executor;
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Clone, Copy)]
pub struct Options {
    pub max_page_size: usize,
    pub max_connections: usize,
    pub wait_timeout: Duration,
    pub io_timeout: Duration,
}
impl Options {
    fn validate(&self) -> Result<(), Error> {
        if !(1..=65536).contains(&self.max_page_size)
            || !(1..=65536).contains(&self.max_connections)
            || self.wait_timeout.is_zero()
            || self.io_timeout.is_zero()
            || self.wait_timeout > Duration::from_secs(86400)
            || self.io_timeout > Duration::from_secs(86400)
        {
            return Err(Error::new(Kind::Pool, "invalid database connection limits"));
        }
        Ok(())
    }
}

enum Backend {
    Sqlite(sqlite::Database),
    #[cfg(feature = "postgres")]
    Postgres(postgres::Database),
}
#[derive(Clone)]
pub struct Database(Arc<Backend>, usize);
impl Database {
    pub fn max_page_size(&self) -> usize {
        self.1
    }
    pub fn is_postgres(&self) -> bool {
        match self.0.as_ref() {
            Backend::Sqlite(_) => false,
            #[cfg(feature = "postgres")]
            Backend::Postgres(_) => true,
        }
    }
    #[cfg(feature = "job")]
    pub(crate) fn connections(&self) -> usize {
        match self.0.as_ref() {
            Backend::Sqlite(database) => database.connections(),
            #[cfg(feature = "postgres")]
            Backend::Postgres(database) => database.connections(),
        }
    }
    /// create 只用于明确的准备命令；普通入口和租户选库必须传 false。
    pub async fn sqlite(
        path: &Path,
        create: bool,
        options: Options,
        cache_size_kib: Option<std::num::NonZeroU32>,
    ) -> Result<Self, Error> {
        Ok(Self(
            Arc::new(Backend::Sqlite(
                sqlite::Database::open(path, create, options, cache_size_kib).await?,
            )),
            options.max_page_size,
        ))
    }
    #[cfg(feature = "postgres")]
    pub async fn postgres(
        config: tokio_postgres::Config,
        tls: Option<crate::tls::ClientTls>,
        options: Options,
    ) -> Result<Self, Error> {
        Ok(Self(
            Arc::new(Backend::Postgres(
                postgres::Database::open(config, tls, options).await?,
            )),
            options.max_page_size,
        ))
    }
    pub async fn acquire(&self) -> Result<Executor, Error> {
        let lease = match self.0.as_ref() {
            Backend::Sqlite(database) => executor::Lease::Sqlite(database.acquire().await?),
            #[cfg(feature = "postgres")]
            Backend::Postgres(database) => executor::Lease::Postgres(database.acquire().await?),
        };
        Ok(Executor::new(lease, self.clone()))
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    #[cfg(feature = "auth")]
    pub(crate) fn unused(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }
}

/// 编译器给各 Model 分配不同常量，不能把文章 ID 误传给用户 Model。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct Id<const MODEL: usize>(pub i64);

impl<'de, const MODEL: usize> serde::Deserialize<'de> for Id<MODEL> {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        let value = <i64 as serde::Deserialize>::deserialize(decoder)?;
        if value <= 0 {
            return Err(serde::de::Error::custom("Model ID must be positive"));
        }
        Ok(Self(value))
    }
}
