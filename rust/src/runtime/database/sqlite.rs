//! SQLite 的池、锁与语句缓存直接使用 deadpool/rusqlite；只处理取消后的连接所有权。
#[cfg(all(test, feature = "process"))]
#[path = "../../../../test/rust/runtime/database/count.rs"]
mod count;
use super::{Error, Kind, Options};
use crate::task::Scope;
use deadpool_sqlite::{Object, Pool, Runtime, rusqlite::Connection};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) struct Database {
    pool: Option<Pool>,
    runtime: tokio::runtime::Handle,
    timeout: Duration,
}
impl Drop for Database {
    fn drop(&mut self) {
        // deadpool 的连接析构会派生阻塞关闭任务，允许池在入口 runtime 之外释放。
        let _entered = self.runtime.enter();
        drop(self.pool.take());
    }
}
impl Database {
    #[cfg(feature = "job")]
    pub(super) fn connections(&self) -> usize {
        self.pool.as_ref().unwrap().status().max_size
    }
    pub async fn open(
        path: &Path,
        create: bool,
        options: Options,
        cache_size_kib: Option<std::num::NonZeroU32>,
    ) -> Result<Self, Error> {
        use deadpool_sqlite::{Hook, HookError, Timeouts};
        options.validate()?;
        if cache_size_kib.is_some_and(|size| size.get() > i32::MAX as u32) {
            return Err(Error::new(
                Kind::Pool,
                "SQLite cache_size_kib exceeds i32::MAX",
            ));
        }
        // 池补充连接也必须遵守 mode=rw；仅先检查文件存在会在删库后偷偷重建。
        let path = path
            .to_str()
            .ok_or_else(|| Error::new(Kind::Connection, "database path is not UTF-8"))?;
        const PATH: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
            .remove(b'/')
            .remove(b'-')
            .remove(b'_')
            .remove(b'.');
        let uri = format!(
            "file:{}?mode={}",
            percent_encoding::utf8_percent_encode(path, PATH),
            if create { "rwc" } else { "rw" },
        );
        let timeout = options.io_timeout;
        let pool = deadpool_sqlite::Config::new(uri).builder(Runtime::Tokio1).unwrap()
            .max_size(options.max_connections)
            .timeouts(Timeouts { wait: Some(options.wait_timeout), create: Some(timeout), recycle: Some(timeout) })
            .post_create(Hook::async_fn(move |connection, _| Box::pin(async move {
                connection.interact(move |connection| {
                    connection.busy_timeout(timeout)?;
                    functions(connection)?;
                    // SQLite 以负数表示 KiB；预算属于每个连接，池补充连接时同样生效。
                    if let Some(size) = cache_size_kib {
                        connection.pragma_update(None, "cache_size", -i64::from(size.get()))?;
                    }
                    connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;")
                }).await.map_err(|error| HookError::message(error.to_string()))?
                    .map_err(HookError::Backend)
            })))
            .build().map_err(|error| Error::new(Kind::Pool, "cannot create SQLite pool").caused_by(error))?;
        // 连接由首次领取打开；语言启动的结构核验会领取，不额外预热再归还。
        Ok(Self {
            pool: Some(pool),
            runtime: tokio::runtime::Handle::current(),
            timeout,
        })
    }
    pub async fn acquire(&self) -> Result<Lease, Error> {
        let object = self.pool.as_ref().unwrap().get().await.map_err(|error| {
            let kind = match &error {
                deadpool_sqlite::PoolError::Timeout(deadpool_sqlite::TimeoutType::Wait) => {
                    Kind::PoolExhausted
                }
                deadpool_sqlite::PoolError::Timeout(_) => Kind::Timeout,
                deadpool_sqlite::PoolError::Closed => Kind::Pool,
                _ => Kind::Connection,
            };
            Error::new(kind, "cannot acquire SQLite connection").caused_by(error)
        })?;
        Ok(Lease {
            owned: Some(Owned {
                object: Some(object),
                reusable: true,
                runtime: self.runtime.clone(),
            }),
            timeout: self.timeout,
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }
}

struct Owned {
    object: Option<Object>,
    reusable: bool,
    runtime: tokio::runtime::Handle,
}
impl Drop for Owned {
    fn drop(&mut self) {
        let _entered = self.runtime.enter();
        if let Some(object) = self.object.take() {
            if self.reusable {
                drop(object);
            } else {
                drop(Object::take(object));
            }
        }
    }
}
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
pub(super) struct Lease {
    owned: Option<Owned>,
    timeout: Duration,
    cancelled: Arc<AtomicBool>,
}
impl Lease {
    pub async fn call<T: Send + 'static>(
        &mut self,
        scope: &Scope,
        call: impl FnOnce(&mut Connection, &dyn Fn() -> Result<(), Error>) -> Result<T, Error>
        + Send
        + 'static,
    ) -> Result<T, Error> {
        let mut owned = self
            .owned
            .take()
            .ok_or_else(|| Error::new(Kind::Cancelled, "SQLite connection was discarded"))?;
        owned.reusable = false;
        // 租约上的 SQL 串行执行；前次已移除 progress handler 才能复用此标志。
        // 取消后 owned 不再归还，本租约也不能重置仍在执行的工作。
        self.cancelled.store(false, Ordering::Release);
        let cancel = Cancel(self.cancelled.clone());
        let signal = cancel.0.clone();
        let deadline = Instant::now() + self.timeout;
        let work = scope.parallel(move || {
            let completed = (|| {
                let mut connection =
                    owned.object.as_ref().unwrap().lock().map_err(|_| {
                        Error::new(Kind::Connection, "SQLite connection was poisoned")
                    })?;
                check(&signal, deadline)?;
                let progress = signal.clone();
                connection.progress_handler(
                    1000,
                    Some(move || progress.load(Ordering::Acquire) || Instant::now() >= deadline),
                )?;
                let result = call(&mut connection, &|| check(&signal, deadline));
                connection.progress_handler(0, None::<fn() -> bool>)?;
                check(&signal, deadline)?;
                Ok::<_, Error>((result, connection.is_autocommit()))
            })();
            (owned, completed)
        });
        let (mut owned, completed) = tokio::time::timeout_at(deadline.into(), work)
            .await
            .map_err(|_| Error::new(Kind::Timeout, "SQLite operation deadline exceeded"))??;
        let (result, autocommit) = completed?;
        if result.as_ref().is_err_and(|error| {
            matches!(
                error.kind,
                Kind::Connection | Kind::Timeout | Kind::Cancelled
            )
        }) {
            return result;
        }
        // 未结束的事务保留连接供下一条语句使用，但丢弃 Executor 时不能归还池。
        owned.reusable = autocommit;
        self.owned = Some(owned);
        result
    }
}
fn check(signal: &AtomicBool, deadline: Instant) -> Result<(), Error> {
    if signal.load(Ordering::Acquire) {
        Err(Error::new(Kind::Cancelled, "SQLite operation cancelled"))
    } else if Instant::now() >= deadline {
        Err(Error::new(
            Kind::Timeout,
            "SQLite operation deadline exceeded",
        ))
    } else {
        Ok(())
    }
}

fn functions(connection: &Connection) -> deadpool_sqlite::rusqlite::Result<()> {
    use deadpool_sqlite::rusqlite::{Error as SqliteError, functions::FunctionFlags};
    let deterministic = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    connection.create_scalar_function("_dever_json", 1, deterministic, |context| {
        let text = context
            .get_raw(0)
            .as_str()
            .map_err(|error| SqliteError::UserFunctionError(Box::new(error)))?;
        Ok(crate::wire::document::shape(text).is_ok())
    })?;
    connection.create_scalar_function("_dever_length", 1, deterministic, |context| {
        context
            .get_raw(0)
            .as_str()
            .map(|text| text.chars().count() as i64)
            .map_err(|error| SqliteError::UserFunctionError(Box::new(error)))
    })?;
    connection.create_scalar_function("_dever_decimal", 5, deterministic, |context| {
        let Some(text) = context.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        super::scalar::decimal::decode(&text, context.get(1)?, context.get(2)?)
            .and_then(|value| {
                super::scalar::decimal::encode(value, context.get(3)?, context.get(4)?)
            })
            .map(Some)
            .map_err(|error| SqliteError::UserFunctionError(Box::new(error)))
    })?;
    connection.create_scalar_function("_dever_decimal_literal", 3, deterministic, |context| {
        let text: String = context.get(0)?;
        crate::value::decimal::Decimal::parse(&text)
            .map_err(|message| super::Error::new(super::Kind::InvalidData, message))
            .and_then(|value| {
                super::scalar::decimal::encode(value, context.get(1)?, context.get(2)?)
            })
            .map_err(|error| SqliteError::UserFunctionError(Box::new(error)))
    })?;
    connection.create_scalar_function(
        "_dever_uuid_v7",
        0,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_INNOCUOUS,
        |_| {
            super::scalar::generated_uuid()
                .map(|value| value.as_bytes().to_vec())
                .map_err(|error| SqliteError::UserFunctionError(Box::new(error)))
        },
    )
}
