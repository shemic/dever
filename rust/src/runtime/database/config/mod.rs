//! 配置只在启动解码一次；普通打开不创建数据库，准备命令显式选择 create。
use super::{Database, Error, Kind, Options};
#[cfg(feature = "auth")]
mod tenant;
use serde::Deserialize;
use std::{
    path::{Component, Path},
    time::Duration,
};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Config {
    Sqlite {
        path: String,
        tenant_directory: Option<String>,
        cache_size_kib: Option<std::num::NonZeroU32>,
        #[serde(default = "page_size")]
        max_page_size: usize,
        #[serde(default = "one")]
        max_connections: usize,
        #[serde(default = "wait")]
        wait_timeout_ms: u64,
        #[serde(default = "io")]
        io_timeout_ms: u64,
    },
    #[cfg(feature = "postgres")]
    Postgres {
        url: String,
        tenant_database_prefix: Option<String>,
        tls: Tls,
        #[serde(default = "page_size")]
        max_page_size: usize,
        #[serde(default = "one")]
        max_connections: usize,
        #[serde(default = "wait")]
        wait_timeout_ms: u64,
        #[serde(default = "io")]
        io_timeout_ms: u64,
    },
}
#[cfg(feature = "postgres")]
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    System,
    Disabled,
}
fn page_size() -> usize {
    100
}
fn one() -> usize {
    1
}
fn wait() -> u64 {
    5000
}
fn io() -> u64 {
    30000
}
impl crate::wire::setting::Decode for Config {
    fn decode<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        Self::deserialize(decoder)
    }
}
impl Config {
    /// 后端由启动配置选择；编入 PostgreSQL 支持不等于本次运行需要网络驱动。
    pub fn needs_io(&self) -> bool {
        match self {
            Self::Sqlite { .. } => false,
            #[cfg(feature = "postgres")]
            Self::Postgres { .. } => true,
        }
    }

    pub async fn open(&self, root: &Path, create: bool) -> Result<Database, Error> {
        match self {
            Self::Sqlite {
                path,
                tenant_directory: _,
                cache_size_kib,
                max_page_size,
                max_connections,
                wait_timeout_ms,
                io_timeout_ms,
            } => {
                let path = Path::new(path);
                if path.as_os_str().is_empty()
                    || path
                        .components()
                        .any(|c| !matches!(c, Component::Normal(_)))
                {
                    return Err(Error::new(
                        Kind::Connection,
                        "database path must be relative to the application directory",
                    ));
                }
                Database::sqlite(
                    &root.join(path),
                    create,
                    options(
                        *max_page_size,
                        *max_connections,
                        *wait_timeout_ms,
                        *io_timeout_ms,
                    ),
                    *cache_size_kib,
                )
                .await
            }
            #[cfg(feature = "postgres")]
            Self::Postgres {
                url,
                tenant_database_prefix: _,
                tls,
                max_page_size,
                max_connections,
                wait_timeout_ms,
                io_timeout_ms,
            } => {
                let config = url.parse().map_err(|error| {
                    Error::new(Kind::Connection, "invalid PostgreSQL configuration")
                        .caused_by(error)
                })?;
                let tls = match tls {
                    Tls::Disabled => None,
                    Tls::System => Some(crate::tls::system()),
                };
                Database::postgres(
                    config,
                    tls,
                    options(
                        *max_page_size,
                        *max_connections,
                        *wait_timeout_ms,
                        *io_timeout_ms,
                    ),
                )
                .await
            }
        }
    }
}
fn options(
    max_page_size: usize,
    max_connections: usize,
    wait_timeout_ms: u64,
    io_timeout_ms: u64,
) -> Options {
    Options {
        max_page_size,
        max_connections,
        wait_timeout: Duration::from_millis(wait_timeout_ms),
        io_timeout: Duration::from_millis(io_timeout_ms),
    }
}
