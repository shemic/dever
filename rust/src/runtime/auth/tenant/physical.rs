//! 普通选择只打开已有物理库；创建仅供显式租户迁移调用。
use super::*;
impl Backend {
    pub(super) fn location(&self) -> String {
        match self {
            Self::Sqlite { directory, .. } => format!("sqlite:{}", directory.display()),
            #[cfg(feature = "postgres")]
            Self::Postgres { config, prefix, .. } => format!(
                "postgres:{:?}:{:?}:{prefix}",
                config.get_hosts(),
                config.get_ports()
            ),
        }
    }
}
impl Directory {
    pub(super) async fn open(&self, scope: &Scope, tenant: i64) -> Result<Database, Error> {
        self.physical(scope, tenant, false).await
    }
    pub(super) async fn physical(
        &self,
        scope: &Scope,
        tenant: i64,
        create: bool,
    ) -> Result<Database, Error> {
        match &self.backend {
            Backend::Sqlite {
                directory,
                options,
                cache_size_kib,
            } => {
                let path = directory.join(format!("{tenant}.sqlite"));
                let checked = path.clone();
                scope
                    .parallel(move || match std::fs::symlink_metadata(checked) {
                        Ok(metadata) if metadata.file_type().is_file() => Ok(()),
                        Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
                            Ok(())
                        }
                        Err(error) => Err(error),
                        Ok(_) => Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "tenant database must be a regular file",
                        )),
                    })
                    .await?
                    .map_err(|error| {
                        Error::new(Kind::Connection, "tenant database is missing or invalid")
                            .caused_by(error)
                    })?;
                Database::sqlite(&path, create, *options, *cache_size_kib).await
            }
            #[cfg(feature = "postgres")]
            Backend::Postgres {
                config,
                tls,
                prefix,
                options,
            } => {
                let name = format!("{prefix}_{tenant}");
                if create {
                    let admin =
                        Database::postgres(config.as_ref().clone(), tls.clone(), *options).await?;
                    admin.create_tenant_database(&name).await?;
                }
                let mut config = config.as_ref().clone();
                config.dbname(name);
                Database::postgres(config, tls.clone(), *options).await
            }
        }
    }
}
