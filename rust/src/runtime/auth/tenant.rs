//! 可信租户选择物理库；只打开已准备的库，池容量和闲置回收不影响活动租约。
mod physical;
mod storage;
use super::{Error as AuthError, Verified};
use crate::{
    database::{Database, Error, Kind, Options, Parameter, Sql},
    task::Scope,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
pub(super) use storage::component_enabled;
pub use storage::{Schema, Settings, Storage};
use tokio::sync::Mutex;

pub const CATALOG: Sql = Sql {
    sqlite: "CREATE TABLE _dever_tenant_database(id INTEGER PRIMARY KEY CHECK(id>0), state TEXT NOT NULL CHECK(state IN ('preparing','ready','disabled')), revision TEXT NOT NULL)",
    postgres: "CREATE TABLE _dever_tenant_database(id BIGINT PRIMARY KEY CHECK(id>0), state TEXT NOT NULL CHECK(state IN ('preparing','ready','disabled')), revision TEXT NOT NULL)",
};

pub enum Backend {
    Sqlite {
        directory: PathBuf,
        options: Options,
        cache_size_kib: Option<std::num::NonZeroU32>,
    },
    #[cfg(feature = "postgres")]
    Postgres {
        config: Box<tokio_postgres::Config>,
        tls: Option<crate::tls::ClientTls>,
        prefix: String,
        options: Options,
    },
}
pub struct Directory {
    control: Database,
    backend: Backend,
    revision: String,
    models: &'static [(&'static str, Sql)],
    roles: bool,
    max_pools: usize,
    idle: Duration,
    binding: usize,
    pools: Arc<Mutex<HashMap<(usize, i64), Cached>>>,
}
struct Cached {
    database: Database,
    used: Instant,
}

#[derive(Clone)]
pub struct Selection {
    tenant: i64,
    database: Database,
}
impl Selection {
    pub fn tenant(&self) -> i64 {
        self.tenant
    }
    pub fn database(&self) -> &Database {
        &self.database
    }
}

impl Directory {
    pub fn new(
        control: Database,
        backend: Backend,
        revision: String,
        models: &'static [(&'static str, Sql)],
        limits: (usize, Duration),
    ) -> Result<Self, Error> {
        let (max_pools, idle) = limits;
        if !(1..=65536).contains(&max_pools)
            || idle.is_zero()
            || idle > Duration::from_secs(86400)
            || revision.is_empty()
        {
            return Err(Error::new(
                Kind::InvalidData,
                "invalid tenant pool configuration",
            ));
        }
        match &backend {
            Backend::Sqlite { .. } => {}
            #[cfg(feature = "postgres")]
            Backend::Postgres { prefix, .. } => {
                if prefix.is_empty()
                    || prefix.len() > 43
                    || !prefix.as_bytes()[0].is_ascii_lowercase()
                    || !prefix.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                    })
                {
                    return Err(Error::new(
                        Kind::InvalidData,
                        "invalid tenant database prefix",
                    ));
                }
            }
        }
        Ok(Self {
            control,
            backend,
            revision,
            models,
            roles: false,
            max_pools,
            idle,
            binding: 0,
            pools: Arc::new(Mutex::new(HashMap::new())),
        })
    }
    pub async fn select(&self, scope: &Scope, identity: &Verified) -> Result<Selection, AuthError> {
        let tenant = identity.tenant().ok_or(AuthError::Forbidden)?;
        self.ready(scope, tenant).await?;
        self.cached(scope, tenant).await.map_err(Into::into)
    }
    async fn ready(&self, scope: &Scope, tenant: i64) -> Result<(), AuthError> {
        // 每次入口重新读取可变状态；之前已认证或缓存命中不能绕过停用。
        let record = self
            .control
            .acquire()
            .await?
            .query_one(
                scope,
                Sql::same("SELECT state,revision FROM _dever_tenant_database WHERE id=$1"),
                vec![Parameter::Integer(tenant)],
                |row| Ok((row.get::<String>(0)?, row.get::<String>(1)?)),
            )
            .await?;
        let Some((state, revision)) = record else {
            return Err(AuthError::Forbidden);
        };
        if state != "ready" {
            return Err(AuthError::Forbidden);
        }
        if revision != self.revision {
            return Err(Error::new(Kind::Migration, "tenant database revision is outdated").into());
        }
        Ok(())
    }
    async fn cached(&self, scope: &Scope, tenant: i64) -> Result<Selection, Error> {
        let mut pools = self.pools.lock().await;
        let now = Instant::now();
        pools
            .retain(|_, pool| !pool.database.unused() || now.duration_since(pool.used) < self.idle);
        let key = (self.binding, tenant);
        if let Some(pool) = pools.get_mut(&key) {
            pool.used = now;
            return Ok(Selection {
                tenant,
                database: pool.database.clone(),
            });
        }
        if pools.len() == self.max_pools {
            let idle = pools
                .iter()
                .filter(|(_, pool)| pool.database.unused())
                .min_by_key(|(_, pool)| pool.used)
                .map(|(id, _)| *id);
            let Some(idle) = idle else {
                return Err(Error::new(
                    Kind::PoolExhausted,
                    "all tenant pools are active",
                ));
            };
            pools.remove(&idle);
        }
        // 冷打开串行化以保持总池限额，不再造按租户的后台调度器。
        let database = self.open(scope, tenant).await?;
        database
            .acquire()
            .await?
            .verify_schema(scope, self.models)
            .await?;
        if self.roles {
            database
                .acquire()
                .await?
                .verify_schema(scope, &super::schema::ROLES)
                .await?;
        }
        pools.insert(
            key,
            Cached {
                database: database.clone(),
                used: now,
            },
        );
        Ok(Selection { tenant, database })
    }
}
