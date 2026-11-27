//! PostgreSQL 连接、缓存和协议任务由 deadpool/tokio-postgres 持有。
use super::{Error, Kind, Options};
use deadpool_postgres::{Manager, Object, Pool, RecyclingMethod, Runtime, Timeouts};
use std::time::Duration;
mod alter;
pub(super) mod catalog;
mod changes;
mod constraints;
pub(super) use changes::Changes;
mod history;
pub(super) mod schema;

pub(super) struct Database {
    pub(super) changes: Box<Changes>,
    pool: Pool,
    pub(super) timeout: Duration,
}
impl Database {
    #[cfg(feature = "job")]
    pub(super) fn connections(&self) -> usize {
        self.pool.status().max_size
    }
    pub async fn open(
        mut config: tokio_postgres::Config,
        tls: Option<crate::tls::ClientTls>,
        options: Options,
    ) -> Result<Self, Error> {
        options.validate()?;
        let manager_config = deadpool_postgres::ManagerConfig {
            recycling_method: RecyclingMethod::Fast,
        };
        let changes = Box::new(Changes::new(config.clone(), tls.clone()));
        let manager = match tls {
            Some(tls) => {
                config.ssl_mode(tokio_postgres::config::SslMode::Require);
                Manager::from_config(config, tls.postgres(), manager_config)
            }
            None => {
                config.ssl_mode(tokio_postgres::config::SslMode::Disable);
                Manager::from_config(config, tokio_postgres::NoTls, manager_config)
            }
        };
        let pool = Pool::builder(manager)
            .runtime(Runtime::Tokio1)
            .max_size(options.max_connections)
            .timeouts(Timeouts {
                wait: Some(options.wait_timeout),
                create: Some(options.io_timeout),
                recycle: Some(options.io_timeout),
            })
            .build()
            .map_err(|error| {
                Error::new(Kind::Pool, "cannot create PostgreSQL pool").caused_by(error)
            })?;
        let database = Self {
            changes,
            pool,
            timeout: options.io_timeout,
        };
        drop(database.acquire().await?);
        Ok(database)
    }
    pub async fn acquire(&self) -> Result<Lease, Error> {
        let object = self.pool.get().await.map_err(|error| {
            let kind = match &error {
                deadpool_postgres::PoolError::Timeout(deadpool_postgres::TimeoutType::Wait) => {
                    Kind::PoolExhausted
                }
                deadpool_postgres::PoolError::Timeout(_) => Kind::Timeout,
                deadpool_postgres::PoolError::Closed => Kind::Pool,
                _ => Kind::Connection,
            };
            Error::new(kind, "cannot acquire PostgreSQL connection").caused_by(error)
        })?;
        Ok(Lease {
            owned: Some(Owned {
                object: Some(object),
                reusable: true,
            }),
            timeout: self.timeout,
            transaction: false,
        })
    }
}
struct Owned {
    object: Option<Object>,
    reusable: bool,
}
impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(object) = self.object.take() {
            if self.reusable {
                drop(object);
            } else {
                drop(Object::take(object));
            }
        }
    }
}
pub(super) struct Lease {
    owned: Option<Owned>,
    timeout: Duration,
    transaction: bool,
}
impl Lease {
    pub async fn call<T>(
        &mut self,
        call: impl AsyncFnOnce(&mut deadpool_postgres::Client) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut owned = self
            .owned
            .take()
            .ok_or_else(|| Error::new(Kind::Cancelled, "PostgreSQL connection was discarded"))?;
        owned.reusable = false;
        let result = tokio::time::timeout(self.timeout, call(owned.object.as_mut().unwrap()))
            .await
            .map_err(|_| Error::new(Kind::Timeout, "PostgreSQL operation deadline exceeded"))?;
        if !result.as_ref().is_err_and(|error| {
            matches!(
                error.kind,
                Kind::Connection | Kind::Timeout | Kind::Cancelled
            )
        }) {
            owned.reusable = !self.transaction;
            self.owned = Some(owned);
        }
        result
    }
    pub fn transaction(&mut self, active: bool) {
        self.transaction = active;
        if let Some(owned) = &mut self.owned {
            owned.reusable = !active;
        }
    }
}
