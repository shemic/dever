//! 配置派生物理库位置；租户 ID 不能成为路径或连接串输入。
use super::*;
use crate::{auth::tenant::Backend, task::Scope};

impl Config {
    pub async fn tenant_backend(
        &self,
        root: &Path,
        scope: &Scope,
        prepare: bool,
        platforms: &[&Config],
    ) -> Result<Backend, Error> {
        match self {
            Self::Sqlite {
                tenant_directory,
                cache_size_kib,
                max_page_size,
                max_connections,
                wait_timeout_ms,
                io_timeout_ms,
                ..
            } => {
                let directory = tenant_directory
                    .as_ref()
                    .ok_or_else(|| Error::new(Kind::Connection, "tenant_directory is required"))?;
                if directory.is_empty()
                    || Path::new(directory)
                        .components()
                        .any(|c| !matches!(c, Component::Normal(_)))
                {
                    return Err(Error::new(
                        Kind::Connection,
                        "tenant_directory must be relative to the application",
                    ));
                }
                let directory = root.join(directory);
                let base = root.to_path_buf();
                let mut platform_paths = Vec::new();
                for config in platforms {
                    match config {
                        Self::Sqlite { path, .. } => platform_paths.push(root.join(path)),
                        #[cfg(feature = "postgres")]
                        Self::Postgres { .. } => {}
                    }
                }
                let directory = scope
                    .parallel(move || -> Result<_, Error> {
                        if prepare {
                            std::fs::create_dir_all(&directory).map_err(|e| {
                                Error::new(Kind::Connection, "cannot prepare tenant directory")
                                    .caused_by(e)
                            })?;
                        }
                        let directory = directory.canonicalize().map_err(|e| {
                            Error::new(Kind::Connection, "tenant directory is unavailable")
                                .caused_by(e)
                        })?;
                        let base = base.canonicalize().map_err(|e| {
                            Error::new(Kind::Connection, "application directory is unavailable")
                                .caused_by(e)
                        })?;
                        if !directory.starts_with(base) {
                            return Err(Error::new(
                                Kind::Connection,
                                "tenant directory escapes application storage",
                            ));
                        }
                        for path in platform_paths {
                            let path = path.canonicalize().map_err(|e| {
                                Error::new(Kind::Connection, "platform database is unavailable")
                                    .caused_by(e)
                            })?;
                            if path.parent() == Some(directory.as_path())
                                && path
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .is_some_and(positive_suffix)
                                && path.extension().is_some_and(|s| s == "sqlite")
                            {
                                return Err(Error::new(
                                    Kind::Connection,
                                    "tenant storage overlaps a platform database",
                                ));
                            }
                        }
                        Ok(directory)
                    })
                    .await??;
                Ok(Backend::Sqlite {
                    directory,
                    cache_size_kib: *cache_size_kib,
                    options: options(
                        *max_page_size,
                        *max_connections,
                        *wait_timeout_ms,
                        *io_timeout_ms,
                    ),
                })
            }
            #[cfg(feature = "postgres")]
            Self::Postgres {
                url,
                tls,
                tenant_database_prefix,
                max_page_size,
                max_connections,
                wait_timeout_ms,
                io_timeout_ms,
            } => {
                let prefix = tenant_database_prefix.as_ref().ok_or_else(|| {
                    Error::new(Kind::Connection, "tenant_database_prefix is required")
                })?;
                let config: tokio_postgres::Config = url.parse().map_err(|e| {
                    Error::new(Kind::Connection, "invalid PostgreSQL configuration").caused_by(e)
                })?;
                for other in platforms {
                    if let Self::Postgres { url, .. } = other {
                        let other: tokio_postgres::Config = url.parse().map_err(|e| {
                            Error::new(Kind::Connection, "invalid PostgreSQL configuration")
                                .caused_by(e)
                        })?;
                        if config.get_hosts() == other.get_hosts()
                            && config.get_ports() == other.get_ports()
                            && other
                                .get_dbname()
                                .and_then(|name| name.strip_prefix(&format!("{prefix}_")))
                                .is_some_and(positive_suffix)
                        {
                            return Err(Error::new(
                                Kind::Connection,
                                "tenant storage overlaps a platform database",
                            ));
                        }
                    }
                }
                Ok(Backend::Postgres {
                    config: Box::new(config),
                    tls: match tls {
                        Tls::Disabled => None,
                        Tls::System => Some(crate::tls::system()),
                    },
                    prefix: prefix.clone(),
                    options: options(
                        *max_page_size,
                        *max_connections,
                        *wait_timeout_ms,
                        *io_timeout_ms,
                    ),
                })
            }
        }
    }
}
fn positive_suffix(value: &str) -> bool {
    value
        .parse::<i64>()
        .is_ok_and(|id| id > 0 && id.to_string() == value)
}

#[cfg(feature = "postgres")]
impl Database {
    pub(crate) async fn create_tenant_database(&self, name: &str) -> Result<(), Error> {
        let mut executor = self.acquire().await?;
        let crate::database::executor::Lease::Postgres(lease) = &mut executor.lease else {
            unreachable!()
        };
        lease
            .call(async |client| {
                if client
                    .query_opt("SELECT 1 FROM pg_database WHERE datname=$1", &[&name])
                    .await?
                    .is_none()
                {
                    // 名称只来自已验证的配置前缀与内部正整数 ID。
                    client
                        .batch_execute(&format!("CREATE DATABASE \"{name}\""))
                        .await?;
                }
                Ok(())
            })
            .await
    }
}
